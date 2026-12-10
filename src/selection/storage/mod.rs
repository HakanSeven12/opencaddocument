#![doc = include_str!("../../../docs/selection-storage.md")]

use super::{DocumentSelection, RequirementDisposition};

mod frame;
mod model;
mod strict;
mod validate;
mod wire;

/// Category of an envelope, wire or selection validation error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SelectionStorageErrorKind {
    InvalidEnvelope,
    UnsupportedVersion,
    UnsupportedKind,
    Truncated,
    TrailingData,
    LimitExceeded,
    InvalidBody,
    InvalidSelection,
}

/// A failure to encode or reopen a selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionStorageError {
    pub kind: SelectionStorageErrorKind,
    /// Byte offset from the beginning of the envelope, when available.
    pub offset: Option<usize>,
    /// JSON Pointer into the body, when available.
    pub path: Option<String>,
    pub message: String,
}

impl std::fmt::Display for SelectionStorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)?;
        if let Some(offset) = self.offset {
            write!(f, " at byte {offset}")?;
        }
        if let Some(path) = &self.path {
            write!(f, " ({path})")?;
        }
        Ok(())
    }
}

impl std::error::Error for SelectionStorageError {}

type Result<T> = std::result::Result<T, SelectionStorageError>;

fn error(kind: SelectionStorageErrorKind, message: impl Into<String>) -> SelectionStorageError {
    SelectionStorageError {
        kind,
        offset: None,
        path: None,
        message: message.into(),
    }
}

/// Write one selection using the earliest storage version that can represent its owners.
pub fn encode(selection: &DocumentSelection) -> Result<Vec<u8>> {
    encode_versioned(selection).map(|(_, bytes)| bytes)
}

pub(crate) fn encode_versioned(selection: &DocumentSelection) -> Result<(u16, Vec<u8>)> {
    let mut version = selection
        .requirements()
        .iter()
        .filter_map(|r| match r.disposition {
            RequirementDisposition::Context(role) => Some(frame::Version::for_role(role)),
            _ => None,
        })
        .max()
        .unwrap_or(frame::Version::V1);
    if selection
        .records()
        .iter()
        .any(|r| matches!(r.payload, super::SelectionPayload::Entity(_)))
    {
        version = frame::Version::V4;
    }
    if selection.records().iter().any(|r| matches!(&r.payload, super::SelectionPayload::Entity(e) if matches!(e.as_ref(), crate::EntityType::Polyline2D(_)))) {
        version = frame::Version::V5;
    }
    validate::selection(selection, version)?;
    Ok((version as u16, wire::write(selection, version)?))
}

/// Read one versioned selection into owned model values.
pub fn decode(bytes: &[u8]) -> Result<DocumentSelection> {
    decode_versioned(bytes).map(|(_, selection)| selection)
}

pub(crate) fn decode_versioned(bytes: &[u8]) -> Result<(u16, DocumentSelection)> {
    let (version, body) = frame::body(bytes)?;
    let selection = wire::read(body, version)?;
    validate::selection(&selection, version)?;
    Ok((version as u16, selection))
}
