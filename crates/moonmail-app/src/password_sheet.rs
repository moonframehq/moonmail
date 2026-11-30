//! The account password prompt of builds without helper programs: an
//! NSAlert with an NSSecureTextField. The text goes straight from AppKit into
//! a `SecretString`; it never reaches Luau, snapshots or logs.

use {
    moonmail_network::SecretString,
    objc2::{MainThreadMarker, MainThreadOnly},
    objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSSecureTextField},
    objc2_foundation::{NSPoint, NSRect, NSSize, NSString},
};

/// Asks for the credential of `email`; `None` when the person cancels.
pub fn ask(mtm: MainThreadMarker, email: &str) -> Option<SecretString> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Connect to Moonmail"));
    alert.setInformativeText(&NSString::from_str(&format!(
        "Enter the account credential for {email}"
    )));
    alert.addButtonWithTitle(&NSString::from_str("Connect"));
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    let field = NSSecureTextField::initWithFrame(
        NSSecureTextField::alloc(mtm),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(280.0, 24.0)),
    );
    alert.setAccessoryView(Some(&field));
    alert.layout();
    alert.window().setInitialFirstResponder(Some(&field));
    if alert.runModal() != NSAlertFirstButtonReturn {
        return None;
    }
    let value = field.stringValue().to_string();
    // Leave nothing readable in the field once the alert is gone.
    field.setStringValue(&NSString::from_str(""));
    Some(SecretString::from(value))
}
