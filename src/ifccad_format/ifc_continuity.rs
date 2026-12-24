//! CAD envelope for an accepted OCS IFC comparison packet.
//!
//! The payload is copied byte for byte. The XRecord's block pointer belongs
//! to the destination drawing and is assigned separately.
use crate::{Document, Handle};
use acadrust::objects::{Dictionary, ObjectType, XRecord, XRecordEntry};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

pub(super) const DICTIONARY: &str = "OPENAEC_IFC_XREF_CONTINUITY";
const MAX_PACKET_BYTES: usize = 64 * 1024 * 1024;
const MAX_CHUNK_BYTES: usize = 240;

pub(super) struct Packet {
    pub token: String,
    pub bytes: Vec<u8>,
}

fn checksum(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn root(document: &Document) -> Result<&Dictionary, String> {
    let handle = document.header.named_objects_dict_handle;
    match document.objects.get(&handle) {
        Some(ObjectType::Dictionary(dictionary)) if dictionary.handle == handle => Ok(dictionary),
        _ => Err("Missing or damaged drawing dictionary".into()),
    }
}

fn dictionary(document: &Document) -> Result<Option<&Dictionary>, String> {
    let root = root(document)?;
    let mut matches = root
        .entries
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case(DICTIONARY));
    let Some((_, handle)) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err("Duplicate IFC continuity dictionary".into());
    }
    match document.objects.get(handle) {
        Some(ObjectType::Dictionary(value))
            if value.handle == *handle && value.owner == root.handle =>
        {
            Ok(Some(value))
        }
        _ => Err("Invalid IFC continuity dictionary owner".into()),
    }
}

/// The comparison packets, which IFCCAD holds as the references they are of.
pub(super) fn held(document: &Document) -> Vec<Handle> {
    let dictionary = dictionary(document).ok().flatten();
    let entries = dictionary.map_or(&[][..], |dictionary| &dictionary.entries);
    entries.iter().map(|(_, handle)| *handle).collect()
}

fn token_is_valid(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 128
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn read_record(record: &XRecord, token: &str) -> Result<(Handle, Packet), String> {
    let [version, block, key, length, count, digest, chunks @ ..] = record.entries.as_slice()
    else {
        return Err("Missing IFC comparison packet header".into());
    };
    if [
        version.code,
        block.code,
        key.code,
        length.code,
        count.code,
        digest.code,
    ] != [90, 330, 1, 91, 92, 1]
        || version.value.as_i32() != Some(1)
        || key.value.as_string() != Some(token)
    {
        return Err("Invalid IFC comparison packet header or token".into());
    }
    let block = block
        .value
        .as_handle()
        .filter(|handle| *handle != Handle::NULL)
        .ok_or("Missing IFC block binding")?;
    let length = length
        .value
        .as_i32()
        .and_then(|length| usize::try_from(length).ok())
        .filter(|length| (1..=MAX_PACKET_BYTES).contains(length))
        .ok_or("Invalid IFC comparison packet length")?;
    if count.value.as_i32().and_then(|n| usize::try_from(n).ok()) != Some(chunks.len())
        || chunks.is_empty()
        || chunks.len() > MAX_PACKET_BYTES / (MAX_CHUNK_BYTES - 3) + 2
    {
        return Err("Invalid IFC comparison packet chunk count".into());
    }
    let mut bytes = Vec::new();
    for chunk in chunks {
        let value = chunk
            .value
            .as_string()
            .filter(|s| chunk.code == 1 && (1..=MAX_CHUNK_BYTES).contains(&s.len()))
            .filter(|s| s.len() <= length - bytes.len())
            .ok_or("Invalid IFC comparison packet chunk")?;
        bytes.extend_from_slice(value.as_bytes());
    }
    if bytes.len() != length || digest.value.as_string() != Some(checksum(&bytes).as_str()) {
        return Err("IFC comparison packet length or checksum mismatch".into());
    }
    Ok((
        block,
        Packet {
            token: token.to_owned(),
            bytes,
        },
    ))
}

pub(super) fn read(document: &Document) -> Result<HashMap<Handle, Packet>, String> {
    let mut packets = HashMap::new();
    if document.header.named_objects_dict_handle == Handle::NULL {
        return Ok(packets);
    }
    let Some(dictionary) = dictionary(document)? else {
        return Ok(packets);
    };
    let mut keys = HashSet::new();
    for (token, handle) in &dictionary.entries {
        if !token_is_valid(token) || !keys.insert(token.to_ascii_lowercase()) {
            return Err("Duplicate or invalid IFC continuity token".into());
        }
        let Some(ObjectType::XRecord(record)) = document.objects.get(handle) else {
            return Err("Missing IFC comparison XRecord".into());
        };
        if record.handle != *handle || record.owner != dictionary.handle {
            return Err("Invalid IFC comparison XRecord owner".into());
        }
        let (block, packet) = read_record(record, token)?;
        if packets.insert(block, packet).is_some() {
            return Err("Several IFC comparison packets bind the same block".into());
        }
    }
    Ok(packets)
}

/// Install the comparison dictionary on the private CAD export candidate.
pub(super) fn write<'a>(
    document: &mut Document,
    packets: impl IntoIterator<Item = (Handle, &'a str, &'a [u8])>,
) -> Result<(), String> {
    let mut records = Vec::new();
    let mut keys = HashSet::new();
    let mut blocks = HashSet::new();
    for (block, token, bytes) in packets {
        if !token_is_valid(token)
            || !keys.insert(token.to_ascii_lowercase())
            || block == Handle::NULL
            || !blocks.insert(block)
            || !(1..=MAX_PACKET_BYTES).contains(&bytes.len())
        {
            return Err("Invalid or duplicate IFC comparison packet binding".into());
        }
        let mut text = std::str::from_utf8(bytes)
            .map_err(|error| format!("IFC comparison packet is not UTF-8: {error}"))?;
        let mut chunks = Vec::new();
        while !text.is_empty() {
            let end = text.floor_char_boundary(MAX_CHUNK_BYTES.min(text.len()));
            chunks.push(XRecordEntry::string(1, &text[..end]));
            text = &text[end..];
        }
        let mut record = XRecord::named(token);
        record.entries = vec![
            XRecordEntry::int32(90, 1),
            XRecordEntry::handle(330, block),
            XRecordEntry::string(1, token),
            XRecordEntry::int32(91, bytes.len() as i32),
            XRecordEntry::int32(92, chunks.len() as i32),
            XRecordEntry::string(1, checksum(bytes)),
        ];
        record.entries.extend(chunks);
        record.synchronize_object_references();
        records.push((token, record));
    }
    if records.is_empty() {
        return Ok(());
    }
    if dictionary(document)?.is_some() {
        return Err("An IFC continuity dictionary already exists".into());
    }
    let root_handle = root(document)?.handle;
    let mut dictionary = Dictionary::new();
    dictionary.handle = document.allocate_handle();
    dictionary.owner = root_handle;
    for (token, mut record) in records {
        record.handle = document.allocate_handle();
        record.owner = dictionary.handle;
        dictionary.add_entry(token, record.handle);
        document
            .objects
            .insert(record.handle, ObjectType::XRecord(record));
    }
    let handle = dictionary.handle;
    document
        .objects
        .insert(handle, ObjectType::Dictionary(dictionary));
    let Some(ObjectType::Dictionary(root)) = document.objects.get_mut(&root_handle) else {
        unreachable!("drawing dictionary was checked before adding records");
    };
    root.add_entry(DICTIONARY, handle);
    Ok(())
}
