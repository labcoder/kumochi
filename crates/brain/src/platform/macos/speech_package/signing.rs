use std::path::Path;

use core_foundation::{
    array::CFArray,
    base::{CFType, TCFType as _},
    dictionary::CFDictionary,
    string::CFString,
    url::CFURL,
};
use kumochi_process::{AppleSigner, SigningInfo};
use kumochi_protocol::constants::{AppleIds, ProductIdentity};
use security_framework::os::macos::code_signing::{Flags, SecCode, SecRequirement, SecStaticCode};

use super::hex;

const RUNTIME: i64 = 0x10000;

pub(super) fn validate(parent: &SecCode, app: &Path) -> Option<()> {
    let (ids, signer) = edition(ProductIdentity::ACTIVE)?;
    let id = ids.brain;
    let helper = sealed(app, &sealed_rule(signer, id).parse().ok()?)?;
    let team = helper_team(&helper, ids)?;
    let digest = helper.unique()?;
    let hash: &[u8; 20] = digest.bytes().try_into().ok()?;
    let exact = live_rule(signer, &team, id, hash)?.parse().ok()?;
    let own = SecCode::for_self(Flags::NONE).ok()?;
    for code in [&own, parent] {
        code.check_validity(Flags::NO_NETWORK_ACCESS, &exact).ok()?;
        if !SigningInfo::valid_status(SigningInfo::status(code)?) {
            return None;
        }
    }
    Some(())
}

/// An admitted edition's identifiers and the one certificate class that signs its helper and
/// worker: Apple Development for Dev, Developer ID Application for Release, never either for
/// both.
fn edition(identity: ProductIdentity) -> Option<(AppleIds, AppleSigner)> {
    let ids = kumochi_storage::instance_edition(identity).ok()?;
    let signer = if identity == ProductIdentity::DEV {
        AppleSigner::Development
    } else {
        AppleSigner::DeveloperIdApplication
    };
    Some((ids, signer))
}

/// The sealed helper's rule before its team is read: the edition's chain and identifier.
fn sealed_rule(signer: AppleSigner, id: &str) -> String {
    format!(r#"{} and identifier "{id}""#, signer.chain())
}

/// The running worker's and parent's rule: that chain, the helper's team, identifier and hash.
fn live_rule(signer: AppleSigner, team: &str, id: &str, hash: &[u8; 20]) -> Option<String> {
    let rule = signer.requirement(team, id)?;
    Some(format!(r#"{rule} and cdhash H"{}""#, hex(hash)))
}

fn sealed(app: &Path, requirement: &SecRequirement) -> Option<SigningInfo> {
    let url = CFURL::from_path(app, true)?;
    let code = SecStaticCode::from_path(&url, Flags::NONE).ok()?;
    let flags = Flags::NO_NETWORK_ACCESS
        | Flags::STRICT_VALIDATE
        | Flags::CHECK_ALL_ARCHITECTURES
        | Flags::CHECK_NESTED_CODE;
    code.check_validity(flags, requirement).ok()?;
    let info = SigningInfo::sealed(&code)?;
    let flags = info.flags()?;
    (flags == RUNTIME).then_some(info)
}

fn helper_team(info: &SigningInfo, ids: AppleIds) -> Option<String> {
    let dict = info.entitlements()?;
    let team = claim(&dict, "com.apple.developer.team-identifier")?;
    approved(&team, &dict, ids).then_some(team)
}

fn claim(dict: &CFDictionary, name: &str) -> Option<String> {
    let raw = dict.find(CFString::new(name).as_CFTypeRef())?;
    // SAFETY: Security returned a CF property list; the dictionary owns this value.
    let value = unsafe { CFType::wrap_under_get_rule(*raw) };
    Some(value.downcast::<CFString>()?.to_string())
}

fn approved(team: &str, dict: &CFDictionary, ids: AppleIds) -> bool {
    let app = "com.apple.application-identifier";
    let Some(text) = claim(dict, app) else {
        return false;
    };
    let Some((prefix, _)) = text.split_once('.') else {
        return false;
    };
    let identifier = |s: &str| {
        s.len() == 10
            && s.bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    };
    if !identifier(team) || !identifier(prefix) {
        return false;
    }
    let qualified = |id| CFString::new(&format!("{prefix}.{id}"));
    let brain = qualified(ids.brain);
    let groups = CFArray::from_CFTypes(&[brain.clone(), qualified(ids.instance_group)]);
    let expected = CFDictionary::from_CFType_pairs(&[
        (CFString::new(app), brain.as_CFType()),
        (
            CFString::new("com.apple.developer.team-identifier"),
            CFString::new(team).into_CFType(),
        ),
        (
            CFString::new("keychain-access-groups"),
            groups.into_CFType(),
        ),
    ]);
    expected.as_CFType() == dict.as_CFType()
}

#[cfg(test)]
mod tests {
    use core_foundation::boolean::CFBoolean;

    use super::*;

    /// Each edition's sealed and live requirements parse and name its own certificate class, Dev's
    /// Apple Development and Release's Developer ID Application, with its brain's identifier, and
    /// never the other's class. Gate has none. Only the requirements' text is read here: no signed
    /// code is checked against them.
    #[test]
    fn each_editions_requirements_name_its_own_certificate_class_and_never_the_others() {
        const DEVELOPMENT: [&str; 2] = ["100.6.2.1]", "100.6.1.12]"];
        const DEVELOPER_ID: [&str; 2] = ["100.6.2.6]", "100.6.1.13]"];
        assert_eq!(edition(ProductIdentity::GATE), None);
        for (identity, ids, own, other) in [
            (
                ProductIdentity::DEV,
                AppleIds::DEV,
                DEVELOPMENT,
                DEVELOPER_ID,
            ),
            (
                ProductIdentity::RELEASE,
                AppleIds::RELEASE,
                DEVELOPER_ID,
                DEVELOPMENT,
            ),
        ] {
            let (found, signer) = edition(identity).expect("an admitted edition");
            assert_eq!(found, ids);
            let live = live_rule(signer, "TESTTEAM01", ids.brain, &[7; 20]).expect("a team");
            for rule in [sealed_rule(signer, ids.brain), live] {
                assert!(rule.parse::<SecRequirement>().is_ok(), "{rule}");
                assert!(own.iter().all(|field| rule.contains(field)), "{rule}");
                assert!(!other.iter().any(|field| rule.contains(field)), "{rule}");
                assert!(rule.contains(&format!(r#"identifier "{}""#, ids.brain)));
            }
        }
    }

    #[test]
    fn the_helper_needs_exact_dev_grants_even_when_the_prefix_differs_from_the_team() {
        let team = "TESTTEAM01";
        let qualified = |id| CFString::new(&format!("TESTPREFIX.{id}"));
        let id = qualified(AppleIds::DEV.brain);
        let group = qualified(AppleIds::DEV.instance_group);
        let groups = CFArray::from_CFTypes(&[id.clone(), group]);
        let mut claims = vec![
            (
                CFString::new("com.apple.application-identifier"),
                id.as_CFType(),
            ),
            (
                CFString::new("com.apple.developer.team-identifier"),
                CFString::new(team).as_CFType(),
            ),
            (CFString::new("keychain-access-groups"), groups.as_CFType()),
        ];
        let valid = |team, pairs: &[_]| {
            approved(
                team,
                &CFDictionary::from_CFType_pairs(pairs).into_untyped(),
                AppleIds::DEV,
            )
        };
        assert!(valid(team, &claims));
        assert!(!valid("OTHERTEAM1", &claims));
        assert!(!valid(team, &claims[..2]));
        claims[0].1 = qualified(AppleIds::RELEASE.brain).as_CFType();
        assert!(!valid(team, &claims));
        claims[0].1 = id.as_CFType();
        claims.push((
            CFString::new("com.apple.security.cs.disable-library-validation"),
            CFBoolean::true_value().as_CFType(),
        ));
        assert!(!valid(team, &claims));
    }
}
