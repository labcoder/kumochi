use std::path::Path;

use core_foundation::{
    array::CFArray,
    base::{CFType, TCFType as _},
    dictionary::CFDictionary,
    string::CFString,
    url::CFURL,
};
use kumochi_process::SigningInfo;
use kumochi_protocol::constants::{AppleIds, ProductIdentity};
use security_framework::os::macos::code_signing::{Flags, SecCode, SecRequirement, SecStaticCode};

use super::hex;

const DEVELOPMENT: &str = "anchor apple generic and \
    certificate 1[field.1.2.840.113635.100.6.2.1] exists and \
    certificate leaf[field.1.2.840.113635.100.6.1.12] exists";
const RUNTIME: i64 = 0x10000;
const VALID: i64 = 1;
const DEBUGGED: i64 = 0x1000_0000;

pub(super) fn validate(parent: &SecCode, app: &Path) -> Option<()> {
    let ids = kumochi_storage::instance_edition(ProductIdentity::ACTIVE).ok()?;
    let id = ids.brain;
    let requirement = format!(r#"{DEVELOPMENT} and identifier "{id}""#);
    let helper = sealed(app, &requirement.parse().ok()?)?;
    let team = helper_team(&helper, ids)?;
    let signer = format!(r#"{DEVELOPMENT} and certificate leaf[subject.OU] = "{team}""#);
    let digest = helper.unique()?;
    let hash: &[u8; 20] = digest.bytes().try_into().ok()?;
    let exact = format!(
        r#"{signer} and identifier "{id}" and cdhash H"{}""#,
        hex(hash)
    )
    .parse()
    .ok()?;
    let own = SecCode::for_self(Flags::NONE).ok()?;
    for code in [&own, parent] {
        code.check_validity(Flags::NO_NETWORK_ACCESS, &exact).ok()?;
        let status = SigningInfo::status(code)?;
        if !live(status) {
            return None;
        }
    }
    Some(())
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

fn live(status: i64) -> bool {
    status & (VALID | DEBUGGED) == VALID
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

    #[test]
    fn dynamic_status_is_not_a_signature_flag_and_debugging_invalidates_a_live_pair() {
        assert!(live(VALID));
        for status in [0, RUNTIME, DEBUGGED, VALID | DEBUGGED] {
            assert!(!live(status));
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
