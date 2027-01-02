use super::*;

#[test]
fn settings_in_the_local_folder_fit_and_a_folder_nested_either_way_doesnt() {
    let local = Path::new("/p/Kumochi");
    assert!(matches!(
        Settings::of(PathBuf::from("/P/kumochi"), local),
        Settings::Local
    ));
    assert!(matches!(
        Settings::of(PathBuf::from("/p/roaming"), local),
        Settings::Apart(roaming) if roaming == Path::new("/p/roaming")
    ));
    let fits = |settings| {
        Profile {
            settings,
            claude: local.to_owned(),
            home: Ok(None),
            keychain: None,
        }
        .fits(local)
    };
    assert!(fits(Settings::Local));
    assert!(fits(Settings::Apart("/p/roaming".into())));
    assert!(!fits(Settings::Apart("/p/Kumochi/roaming".into())));
    assert!(!fits(Settings::Apart("/p".into())));
}

#[test]
fn no_pass_starts_once_the_settle_deadline_has_passed() {
    let deadline = Instant::now() + POLL * 3 / 2;
    let mut starts = Vec::new();

    settle(deadline, || {
        starts.push(Instant::now());
        Pass {
            remaining: Remaining::default(),
            attempted: true,
        }
    });

    assert_ne!(starts.len(), 0);
    assert!(starts.iter().all(|start| *start < deadline));
}

#[test]
fn erase_forgets_every_workers_container_even_when_one_stays() {
    let asked = std::cell::RefCell::new(Vec::new());
    let forgotten = forget_containers(|name| {
        asked.borrow_mut().push(name.to_owned());
        if name == VOICE_CONTAINER {
            Err(std::io::ErrorKind::PermissionDenied.into())
        } else {
            Ok(())
        }
    });
    assert_eq!(
        forgotten.map_err(|error| error.kind()),
        Err(std::io::ErrorKind::PermissionDenied)
    );
    assert_eq!(
        *asked.borrow(),
        [VOICE_CONTAINER, SEAL_CONTAINER, SVG_CONTAINER]
    );
    assert!(forget_containers(|_| Ok(())).is_ok());
}
