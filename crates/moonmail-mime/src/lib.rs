//! MIME adapters with the same owned extraction contract.

mod attachments;
mod list_post;
mod mailparse_adapter;
mod normalize;
mod reader_headers;
mod stalwart;

pub use {
    attachments::{
        AttachmentError, attachment_filenames, attachment_name, derived_name, has_attachments,
    },
    list_post::list_post_address,
    mailparse_adapter::{MailparseError, MailparseParser},
    reader_headers::{ReaderHeaders, reader_headers},
    stalwart::{StalwartError, StalwartParser},
};
