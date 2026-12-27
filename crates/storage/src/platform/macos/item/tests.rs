use kumochi_protocol::constants::{AppleIds, ProductIdentity};
use objc2_core_foundation::CFNumber;

use super::*;

const PREFIX: &str = "PREFIX";
const GROUP: &str = "PREFIX.ai.kumochi.dev.instance";

#[test]
fn admission_needs_this_roles_exact_id_and_the_instance_group_under_the_same_prefix() {
    let ids = AppleIds::DEV;
    let text = |value: &str| CFString::from_str(value);
    let groups = |entries: &[&str]| {
        let entries: Vec<_> = entries.iter().map(|entry| text(entry)).collect();
        let entries: Vec<&CFType> = entries.iter().map(|entry| -> &CFType { entry }).collect();
        CFArray::from_objects(&entries)
    };
    let admit = |role, app_id: &CFType, groups: &CFType| {
        admitted_group(ids, role, Some(app_id), Some(groups))
    };
    let both = groups(&["PREFIX.ai.kumochi.dev.brain", GROUP]);
    let brain = text("PREFIX.ai.kumochi.dev.brain");
    assert_eq!(admit(Role::Brain, &brain, &both), Ok(GROUP.to_owned()));
    let shell_groups = groups(&[GROUP]);
    assert_eq!(
        admit(
            Role::Shell,
            &text("PREFIX.ai.kumochi.dev.shell"),
            &shell_groups
        ),
        Ok(GROUP.to_owned())
    );
    let other = groups(&["QRSTU67890.ai.kumochi.dev.instance"]);
    assert_eq!(
        admit(
            Role::Brain,
            &text("QRSTU67890.ai.kumochi.dev.brain"),
            &other
        ),
        Ok("QRSTU67890.ai.kumochi.dev.instance".to_owned()),
        "a provisioned prefix that isn't the team's is still the prefix"
    );
    for app_id in [
        ".ai.kumochi.dev.brain",
        "ai.kumochi.dev.brain",
        "PREFIX.ai.kumochi.dev.shell",
        "PREFIX.ai.kumochi.brain",
        "*.ai.kumochi.dev.brain",
        "PREFIX*.ai.kumochi.dev.brain",
        "PREFIX.*",
        "PREFIX.ai.kumochi.dev.brainx",
    ] {
        assert_eq!(
            admit(Role::Brain, &text(app_id), &both),
            Err(ItemError::NotAdmitted),
            "{app_id}"
        );
    }
    for (app_id, group) in [
        (".ai.kumochi.dev.brain", ".ai.kumochi.dev.instance"),
        ("*.ai.kumochi.dev.brain", "*.ai.kumochi.dev.instance"),
        (
            "PREFIX.extra.ai.kumochi.dev.brain",
            "PREFIX.extra.ai.kumochi.dev.instance",
        ),
    ] {
        assert_eq!(
            admit(Role::Brain, &text(app_id), &groups(&[group])),
            Err(ItemError::NotAdmitted),
            "{app_id} is refused even when its group is listed"
        );
    }
    let number = CFNumber::new_i32(7);
    assert_eq!(
        admit(Role::Brain, &number, &both),
        Err(ItemError::NotAdmitted)
    );
    assert_eq!(
        admitted_group(ids, Role::Brain, None, Some(&both)),
        Err(ItemError::NotAdmitted)
    );
    assert_eq!(
        admit(Role::Brain, &brain, &text(GROUP)),
        Err(ItemError::NotAdmitted),
        "groups must be an array"
    );
    let group = text(GROUP);
    let mixed = CFArray::<CFType>::from_objects(&[&number, &group]);
    assert_eq!(
        admit(Role::Brain, &brain, &mixed),
        Err(ItemError::NotAdmitted),
        "every group is a string"
    );
    assert_eq!(
        admitted_group(ids, Role::Brain, Some(&brain), None),
        Err(ItemError::NotAdmitted)
    );
    for entries in [
        &["OTHER.ai.kumochi.dev.instance"][..],
        &["PREFIX.*"],
        &["PREFIX.ai.kumochi.dev.brain"],
        &[],
    ] {
        assert_eq!(
            admit(Role::Brain, &brain, &groups(entries)),
            Err(ItemError::NotAdmitted),
            "{entries:?}"
        );
    }
    assert_eq!(PREFIX.len() + 1 + ids.instance_group.len(), GROUP.len());
}

/// The first half of refusing a mixed pair: neither edition's shell or brain is admitted to the
/// other's instance group, whichever of its claims is the other's. Mutation: the app id or the
/// group stops being compared with the edition's own.
#[test]
fn neither_editions_claims_admit_the_other() {
    for (ours, theirs) in [
        (AppleIds::DEV, AppleIds::RELEASE),
        (AppleIds::RELEASE, AppleIds::DEV),
    ] {
        for (role, own, other) in [
            (Role::Brain, ours.brain, theirs.brain),
            (Role::Shell, ours.shell, theirs.shell),
        ] {
            let admit = |id: &str, group: &str| {
                let app_id = CFString::from_str(&format!("{PREFIX}.{id}"));
                let group = CFString::from_str(&format!("{PREFIX}.{group}"));
                let groups = CFArray::<CFType>::from_objects(&[&group]);
                admitted_group(ours, role, Some(&app_id), Some(&groups))
            };
            assert_eq!(
                admit(own, ours.instance_group),
                Ok(format!("{PREFIX}.{}", ours.instance_group))
            );
            for (id, group) in [
                (own, theirs.instance_group),
                (other, ours.instance_group),
                (other, theirs.instance_group),
            ] {
                assert_eq!(
                    admit(id, group),
                    Err(ItemError::NotAdmitted),
                    "{id} {group}"
                );
            }
        }
    }
}

#[test]
fn dev_and_release_have_their_own_item_and_gate_has_none() {
    assert_eq!(instance_edition(ProductIdentity::DEV), Ok(AppleIds::DEV));
    assert_eq!(
        instance_edition(ProductIdentity::RELEASE),
        Ok(AppleIds::RELEASE)
    );
    assert_eq!(
        instance_edition(ProductIdentity::GATE),
        Err(ItemError::NotAdmitted)
    );
}

#[test]
fn statuses_map_by_operation() {
    for op in [Op::Read, Op::Write, Op::Delete] {
        assert_eq!(status(op, 0), Ok(()));
        assert_eq!(status(op, -25308), Err(ItemError::Unavailable));
        assert_eq!(status(op, -34018), Err(ItemError::NotAdmitted));
        assert_eq!(status(op, -25299), Err(ItemError::Failed(-25299)));
        assert_eq!(status(op, -50), Err(ItemError::Failed(-50)));
    }
    assert_eq!(status(Op::Read, -25300), Err(ItemError::Missing));
    assert_eq!(status(Op::Delete, -25300), Err(ItemError::Absent));
    assert_eq!(status(Op::Write, -25300), Err(ItemError::Failed(-25300)));
}

#[test]
fn a_view_holds_a_copy_and_wipes_and_frees_it_once_after_its_last_reference() {
    let before = RELEASED.get();
    let wiped = WIPED.get();
    let view = wiped_view(&[0xA5; 32]).expect("a view");
    assert_eq!(view.to_vec(), [0xA5; 32]);
    let second = view.clone();
    drop(view);
    assert_eq!(RELEASED.get(), before, "a live reference keeps the backing");
    drop(second);
    assert_eq!(RELEASED.get(), before + 1, "the backing was released once");
    assert_eq!(
        WIPED.get(),
        wiped + 1,
        "every backing byte was zero before the free"
    );
    let empty = wiped_view(&[]).expect("an empty view");
    assert_eq!(empty.length(), 0);
}
