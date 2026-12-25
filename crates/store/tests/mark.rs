//! The mark kept in the user's real registry on Windows.

use tetherless_store::{Error, Marks};

#[test]
fn a_mark_survives_and_belongs_to_one_app_at_a_time() {
    let name = format!("test-{}", std::process::id());
    let claim = || Marks::system().unwrap().claim(&name);
    let mark = claim().unwrap();
    assert_eq!(mark.read().unwrap(), None);
    mark.write(u64::MAX - 1).unwrap();
    assert!(matches!(claim(), Err(Error::InUse)));
    drop(mark);

    let mark = claim().unwrap();
    assert_eq!(mark.read().unwrap(), Some(u64::MAX - 1));
    mark.forget().unwrap();
    assert_eq!(claim().unwrap().read().unwrap(), None);
}
