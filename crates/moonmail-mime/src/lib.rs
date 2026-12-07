//! MIME adapters with the same owned extraction contract.

mod attachments;
mod delivered_to;
mod list_post;
mod mailparse_adapter;
mod normalize;
mod reader_headers;
mod safety;
mod stalwart;

pub use {
    attachments::{
        AttachmentError, attachment_filenames, attachment_name, derived_name, has_attachments,
    },
    delivered_to::delivered_to_addresses,
    list_post::list_post_address,
    mailparse_adapter::{MailparseError, MailparseParser},
    reader_headers::{ReaderHeaders, reader_headers},
    safety::{inspect_safety, inspect_safety_with_trust, recompute_summary, registrable_domain},
    stalwart::{StalwartError, StalwartParser},
};
