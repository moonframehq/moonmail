//! Static bridge allowing `moonmail-network` workers to route writes through a
//! shared in-process [`ArchiveWriterHandle`] while keeping standalone CLI and
//! test callers on a direct `&mut Archive`.
use {
    moonmail_store::{Archive, ArchiveWriterHandle, Result},
    std::path::Path,
};

pub(crate) enum SyncStore<'a> {
    Direct(&'a mut Archive),
    Owned(Archive),
    Managed {
        reader: Archive,
        writer: ArchiveWriterHandle,
    },
}

impl<'a> SyncStore<'a> {
    pub(crate) fn direct(archive: &'a mut Archive) -> Self {
        Self::Direct(archive)
    }

    pub(crate) fn open(root: &Path, writer: Option<ArchiveWriterHandle>) -> Result<Self> {
        match writer {
            Some(writer) => Ok(Self::Managed {
                reader: Archive::open_read_only(root)?,
                writer,
            }),
            None => Ok(Self::Owned(Archive::open(root)?)),
        }
    }

    pub(crate) fn managed(root: &Path, writer: ArchiveWriterHandle) -> Result<Self> {
        Ok(Self::Managed {
            reader: Archive::open_read_only(root)?,
            writer,
        })
    }

    pub(crate) fn is_managed(&self) -> bool {
        matches!(self, Self::Managed { .. })
    }

    pub(crate) fn reader(&self) -> &Archive {
        match self {
            Self::Direct(archive) => archive,
            Self::Owned(archive) => archive,
            Self::Managed { reader, .. } => reader,
        }
    }

    pub(crate) fn direct_mut(&mut self) -> Option<&mut Archive> {
        match self {
            Self::Direct(archive) => Some(archive),
            Self::Owned(archive) => Some(archive),
            Self::Managed { .. } => None,
        }
    }

    pub(crate) fn write_low<T, F>(&mut self, label: &'static str, op: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Archive) -> Result<T> + Send + 'static,
    {
        match self {
            Self::Direct(archive) => op(archive),
            Self::Owned(archive) => op(archive),
            Self::Managed { writer, .. } => writer.write_low_labeled(label, op),
        }
    }

    pub(crate) fn write_high<T, F>(&mut self, label: &'static str, op: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Archive) -> Result<T> + Send + 'static,
    {
        match self {
            Self::Direct(archive) => op(archive),
            Self::Owned(archive) => op(archive),
            Self::Managed { writer, .. } => writer.write_high_labeled(label, op),
        }
    }
}
