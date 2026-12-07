//! Durable local archive and rebuildable projections.
mod activity;
mod archive;
mod blobs;
mod correspondents;
mod counts;
mod demo;
mod drafts;
mod dry_run;
mod encrypted_search;
pub use encrypted_search::MAX_ENCRYPTED_SEARCH_MESSAGES;
mod error;
mod expunge;
mod external_blobs;
mod folder_operations;
mod gmail;
mod identities;
mod junk;
mod keywords;
mod lists;
mod mailbox_commands;
mod mailboxes;
mod maildir;
mod moves;
mod msgvault;
mod mute;
mod operations;
mod outbox;
mod partitions;
mod predicates;
mod queries;
mod reader_metadata;
mod recipient_suggestions;
mod relationships;
mod remote_drafts;
mod replies;
mod requests;
mod rules;
mod saved_searches;
mod search;
mod search_sources;
mod sent;
mod sent_copy;
mod spamsieve;
mod spamsieve_scope;
pub use spamsieve_scope::SpamSieveScope;
mod sync_inventory;
mod thread_graph;
mod thread_outline;
mod writer;

pub use {
    activity::{Activity, Call},
    archive::{
        Archive, IncomingMessage, IndexWork, SCHEMA_VERSION, StoredMime, WalCheckpoint,
        display_text,
    },
    blobs::{BlobError, FileBlobs, content_digest},
    correspondents::Correspondent,
    counts::ScopeCount,
    demo::seed_demo,
    drafts::{
        Draft, DraftAttachment, DraftCursor, DraftPage, DraftSummary, MAX_ATTACHMENT_BYTES,
        MAX_DRAFT_ATTACHMENTS, RedirectSource,
    },
    dry_run::DryRun,
    error::{Error, IngestError, Result, SearchError},
    expunge::{DeletionTarget, RemoteOperation},
    folder_operations::{FolderEdit, FolderMember, FolderOperation, FolderOperationSummary},
    gmail::valid_gmail_label,
    identities::Identity,
    junk::{JUNK_KEYWORD, JunkOutcome, NOT_JUNK_KEYWORD},
    keywords::{KeywordLabel, KeywordOperation},
    lists::{ListId, MailingList, canonical_id as canonical_list_id, extract as extract_list_id},
    mailbox_commands::MarkedRead,
    maildir::{MaildirAccount, MaildirFile, MaildirLocation},
    moves::{MoveOperation, MoveTarget},
    msgvault::{MsgvaultAccount, MsgvaultChange, MsgvaultState},
    mute::MuteOutcome,
    operations::{PendingFlag, ReadChange},
    outbox::{FrozenDelivery, OutboxItem, OutboxPage},
    partitions::{PartitionBucket, PartitionField, PartitionPage},
    recipient_suggestions::{RecipientSuggestion, SUGGESTION_WINDOW},
    remote_drafts::RemoteDraftSource,
    requests::AgentRequest,
    rules::{KeywordRule, KeywordRuleRun},
    saved_searches::SavedSearch,
    spamsieve::{SpamSieveJob, SpamSieveSettings},
    sync_inventory::{GmailMetadata, InventoryKind, SyncCheckpoint, SyncFlags, SyncMessage},
    writer::{ArchiveWriter, ArchiveWriterHandle},
};
mod jmap;
mod jmap_emails;
mod jmap_flags;
pub use {
    jmap::{JmapFolder, JmapObservation},
    jmap_emails::JmapEmailHandle,
    jmap_flags::JmapFlag,
};

mod jmap_deletions;
pub use jmap_deletions::JmapDeletion;
