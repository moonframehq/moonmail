use {
    moonmail_calendar::{CalDav, CalendarApi, Error, Invitation, Window},
    std::{
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio},
    },
};
struct Fixture(Child);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Permission to change the test server, from a writable synthetic account.
fn write() -> moonmail_network::Result<moonmail_network::WriteAccess> {
    moonmail_network::Account::fastmail("writer@example.org")?.write_access()
}

#[test]
fn two_accounts_invite_receive_accept_and_reject_stale_reply()
-> Result<(), Box<dyn std::error::Error>> {
    let mut fixture = Fixture(
        Command::new("python3")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/caldav/server.py"
            ))
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let mut endpoint = String::new();
    BufReader::new(fixture.0.stdout.take().ok_or("fixture stdout")?).read_line(&mut endpoint)?;
    let alice = CalDav::new(
        endpoint.trim().parse()?,
        "alice@example.test",
        "fixture".into(),
    )?;
    let bob = CalDav::new(
        endpoint.trim().parse()?,
        "bob@example.test",
        "fixture".into(),
    )?;
    let a = alice.calendars()?.pop().ok_or("Alice calendar")?;
    let b = bob.calendars()?.pop().ok_or("Bob calendar")?;
    assert_eq!(a.name, "Work");
    assert_ne!(a.id, b.id);
    let w = Window {
        start: "2026-12-01".parse()?,
        end: "2027-01-01".parse()?,
    };
    let invite = Invitation::new(
        uuid::Uuid::new_v4(),
        "Review, together",
        "bob@example.test",
        "2026-12-02T10:00:00Z".parse()?,
        "2026-12-02T11:00:00Z".parse()?,
    )?;
    alice.invite(&write()?, &a, &invite)?;
    let original = alice.events(&a, &w)?.pop().ok_or("organizer event")?;
    assert!(!original.pending);
    let received = bob.events(&b, &w)?.pop().ok_or("guest event")?;
    assert!(received.pending);
    assert_eq!(received.title, "Review, together");
    bob.accept(&write()?, &b, &received)?;
    assert!(!bob.events(&b, &w)?.first().ok_or("accepted event")?.pending);
    let updated = alice.events(&a, &w)?.pop().ok_or("organizer reply")?;
    assert_ne!(original.etag, updated.etag);
    assert_eq!(updated.accepted_guests, ["bob@example.test"]);
    assert!(matches!(
        bob.accept(&write()?, &b, &received),
        Err(Error::Status(reqwest::StatusCode::PRECONDITION_FAILED))
    ));
    Ok(())
}
