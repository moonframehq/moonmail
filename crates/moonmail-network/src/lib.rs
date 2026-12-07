//! Connection-owning mail workers and provider authentication.
mod account;
mod account_connection;
mod address_pattern;
mod attached_message;
mod auth;
mod certificate_probe;
mod certificate_trust;
mod composition;
mod credentials;
mod delivery;
mod dry_run;
mod error;
mod folder_operations;
mod folders;
mod forwarding;
mod identities;
mod idle;
mod imap_copy;
mod imap_folders;
mod imap_gmail;
mod imap_inventory;
mod imap_keywords;
mod imap_tls;
mod incoming;
pub mod jmap;
mod jmap_endpoint;
mod jmap_expunge;
mod jmap_push;
mod jmap_submission;
mod jmap_sync;
mod jmap_writes;
mod keywords;
mod live;
mod mailbox_schedule;
mod markdown;
mod message_id;
pub use message_id::message_id;
mod moves;
mod recipients;
mod redirect;
mod remote_drafts;
mod sent_copy;
mod sent_verification;
mod store;
mod submission;
mod sync;
mod write_access;

pub use {
    account::{Account, JmapAuth, Provider, SentCopy, TlsMode, Transport, validate_address},
    account_connection::check_account,
    address_pattern::AddressPattern,
    auth::{Auth, AuthError, LoginSecret, calendar_key, has_packaged_google_client, oauth_bearer},
    certificate_probe::{CertificateDetails, probe_certificates},
    certificate_trust::{
        CertificateError, CertificatePin, certificate_refused, fingerprint,
        smtp_certificate_refused,
    },
    composition::{
        ReplyMode, append_quote, compose_list_reply, compose_reply, compose_reply_for_account,
        compose_reply_with_identities,
    },
    credentials::{CredentialStore, Keychain, KeychainError},
    delivery::{
        DeliveryError, DeliveryResult, send_queued, send_queued_with, send_queued_with_writer,
        send_smtp_with, transmit_queued,
    },
    error::{Error, Result},
    forwarding::{attached_message_name, compose_forward, compose_forward_as_attachment},
    identities::{
        choose_identity, choose_identity_for_account, insert_signature, is_pattern_identity,
        pattern_identity, validate_identity,
    },
    incoming::{
        CopyOutcome, DraftAppend, ExpungeOutcome, FolderOutcome, IncomingMail, InventoryBatch,
        KeywordOutcome, MoveOutcome, Presence, RemoteChanges, RemoteFolder, RemoteMessage,
        RemoteSnapshot, RemoteUid, RustImap, ScanError, ScanOutcome,
    },
    jmap_endpoint::session_url as jmap_session_url,
    live::{LiveAccount, LiveStatus},
    mailbox_schedule::MAX_MINUTES as MAX_SCHEDULE_MINUTES,
    recipients::{editable as editable_recipients, parse_recipients},
    redirect::prepare_redirect,
    secrecy::{ExposeSecret, SecretString},
    sent_copy::{SentCopyError, save_sent_copy},
    sent_verification::{
        SentCopyCheck, check_sent_copy, repair_sent_copy, repair_sent_copy_with_writer,
        verify_sent_copy,
    },
    submission::{
        PrepareError, PreparedMessage, SmtpSubmission, Submission, SubmissionFailure, SubmitError,
        prepare_message, prepare_message_with_attachments,
    },
    sync::{
        SyncError, sync_account, sync_account_cancellable, sync_accounts_with, synchronize,
        synchronize_cancellable,
    },
    write_access::{READ_ONLY_BUILD, WriteAccess},
};
