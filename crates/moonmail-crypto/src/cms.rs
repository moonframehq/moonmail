//! Just enough DER/BER to classify an S/MIME payload before any Security
//! framework decoder sees it. CMSDecoder decodes every nested layer while it
//! reads, and an EnvelopedData layer uses a private key (and may prompt), so
//! the decision to open without consent is made here, from the structure.
//!
//! Only `ContentInfo { id-signedData, SignedData { .., encapContentInfo {
//! id-data, .. } } }` counts as merely signed. Everything else, including a
//! SignedData that wraps another CMS type and any input this walk cannot
//! parse exactly, is treated as encrypted.

/// OID values (without tag and length), RFC 5652 §4 and §5.1.
const ID_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01];
const ID_SIGNED_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02];

const SEQUENCE: u8 = 0x30;
const SET: u8 = 0x31;
const INTEGER: u8 = 0x02;
const OID: u8 = 0x06;
const EXPLICIT_0: u8 = 0xa0;

/// Indefinite-length nesting deeper than this is refused rather than walked.
const MAX_DEPTH: usize = 16;

/// One element: its tag, its contents, and the bytes after it.
struct Element<'a> {
    tag: u8,
    contents: &'a [u8],
    rest: &'a [u8],
}

/// Read one element. Definite contents are bounded exactly; indefinite
/// (BER) contents run to their end-of-contents octets.
fn element(input: &[u8], depth: usize) -> Option<Element<'_>> {
    let (&tag, after_tag) = input.split_first()?;
    // High tag numbers never occur in the fields this walk reads.
    if tag & 0x1f == 0x1f || depth > MAX_DEPTH {
        return None;
    }
    let (&first, after_length) = after_tag.split_first()?;
    match first {
        0x80 => {
            // Indefinite length is only valid for constructed encodings.
            if tag & 0x20 == 0 {
                return None;
            }
            let mut cursor = after_length;
            loop {
                if let Some(rest) = cursor.strip_prefix(&[0x00, 0x00]) {
                    let used = after_length.len() - cursor.len();
                    return Some(Element {
                        tag,
                        contents: &after_length[..used],
                        rest,
                    });
                }
                cursor = element(cursor, depth + 1)?.rest;
            }
        },
        0x00..=0x7f => split(tag, after_length, usize::from(first)),
        0x81..=0x84 => {
            let count = usize::from(first & 0x7f);
            let bytes = after_length.get(..count)?;
            let length = bytes.iter().try_fold(0usize, |length, &byte| {
                length.checked_mul(256)?.checked_add(usize::from(byte))
            })?;
            split(tag, &after_length[count..], length)
        },
        _ => None,
    }
}

fn split(tag: u8, input: &[u8], length: usize) -> Option<Element<'_>> {
    Some(Element {
        tag,
        contents: input.get(..length)?,
        rest: input.get(length..)?,
    })
}

/// Read an element that must carry `tag`.
fn expect(input: &[u8], tag: u8) -> Option<Element<'_>> {
    element(input, 0).filter(|element| element.tag == tag)
}

/// Whether `der` is a ContentInfo holding SignedData over plain `id-data`.
pub fn is_plain_signed_data(der: &[u8]) -> bool {
    plain_signed_data(der, false).is_some()
}

/// Whether `der` is a detached ContentInfo holding SignedData over `id-data`
/// with no encapsulated `eContent` field (so verification covers detached bytes
/// and cannot trigger EnvelopedData private-key access or spoof embedded text).
#[cfg(any(target_os = "macos", test))]
pub fn is_detached_signed_data(der: &[u8]) -> bool {
    plain_signed_data(der, true).is_some()
}

fn plain_signed_data(der: &[u8], require_detached: bool) -> Option<()> {
    // The parse must be exact: bytes after the ContentInfo, after its [0]
    // field, or after the SignedData could hold another structure that the
    // decoder reads but this walk never saw.
    let info = expect(der, SEQUENCE).filter(|info| info.rest.is_empty())?;
    let content_type = expect(info.contents, OID)?;
    if content_type.contents != ID_SIGNED_DATA {
        return None;
    }
    let explicit =
        expect(content_type.rest, EXPLICIT_0).filter(|explicit| explicit.rest.is_empty())?;
    let signed = expect(explicit.contents, SEQUENCE).filter(|signed| signed.rest.is_empty())?;
    let version = expect(signed.contents, INTEGER)?;
    let digests = expect(version.rest, SET)?;
    let encapsulated = expect(digests.rest, SEQUENCE)?;
    let inner_type = expect(encapsulated.contents, OID)?;
    if inner_type.contents != ID_DATA {
        return None;
    }
    if require_detached && !inner_type.rest.is_empty() {
        return None;
    }
    Some(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn tlv(tag: u8, contents: &[u8]) -> Vec<u8> {
        let length = contents.len();
        let mut out = vec![tag];
        if length < 0x80 {
            out.push(length as u8);
        } else {
            out.extend([0x82, (length >> 8) as u8, length as u8]);
        }
        out.extend_from_slice(contents);
        out
    }

    /// A minimal ContentInfo { id-signedData, SignedData } encapsulating
    /// content of type `inner` (OID value bytes).
    pub(crate) fn signed_data(inner: &[u8]) -> Vec<u8> {
        let encapsulated = tlv(SEQUENCE, &tlv(OID, inner));
        let signed = tlv(
            SEQUENCE,
            &[
                tlv(INTEGER, &[1]),
                tlv(SET, &[]),
                encapsulated,
                tlv(SET, &[]),
            ]
            .concat(),
        );
        tlv(
            SEQUENCE,
            &[tlv(OID, ID_SIGNED_DATA), tlv(EXPLICIT_0, &signed)].concat(),
        )
    }

    const ID_ENVELOPED_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x03];

    #[test]
    fn only_signed_data_over_plain_data_opens_without_consent() {
        assert!(is_plain_signed_data(&signed_data(ID_DATA)));
        // Signed-then-encrypted: the signature wraps an enveloped layer.
        assert!(!is_plain_signed_data(&signed_data(ID_ENVELOPED_DATA)));
        let enveloped = tlv(SEQUENCE, &tlv(OID, ID_ENVELOPED_DATA));
        assert!(!is_plain_signed_data(&enveloped));
    }

    #[test]
    fn malformed_or_prefix_only_structures_count_as_encrypted() {
        // The signedData OID followed by an extra arc is a different OID.
        let longer = [ID_SIGNED_DATA, &[0x01]].concat();
        let mut forged = signed_data(ID_DATA);
        let at = forged
            .windows(ID_SIGNED_DATA.len())
            .position(|window| window == ID_SIGNED_DATA)
            .unwrap_or_default();
        forged.splice(
            at - 1..at + ID_SIGNED_DATA.len(),
            [&[10u8][..], &longer].concat(),
        );
        assert!(!is_plain_signed_data(&forged));
        // Truncated, lengths past the end, and trailing garbage inside a
        // definite element.
        let good = signed_data(ID_DATA);
        assert!(!is_plain_signed_data(&good[..good.len() - 3]));
        assert!(!is_plain_signed_data(&[0x30, 0x84, 0xff, 0xff, 0xff, 0xff]));
        assert!(!is_plain_signed_data(b"garbage"));
        assert!(!is_plain_signed_data(&[]));
    }

    #[test]
    fn trailing_bytes_anywhere_in_the_envelope_count_as_encrypted() {
        let enveloped = tlv(SEQUENCE, &tlv(OID, ID_ENVELOPED_DATA));
        // After the whole ContentInfo.
        let after_info = [signed_data(ID_DATA), enveloped.clone()].concat();
        assert!(!is_plain_signed_data(&after_info));
        // After the [0] field, inside the ContentInfo.
        let signed = tlv(
            SEQUENCE,
            &[
                tlv(INTEGER, &[1]),
                tlv(SET, &[]),
                tlv(SEQUENCE, &tlv(OID, ID_DATA)),
                tlv(SET, &[]),
            ]
            .concat(),
        );
        let after_explicit = tlv(
            SEQUENCE,
            &[
                tlv(OID, ID_SIGNED_DATA),
                tlv(EXPLICIT_0, &signed),
                enveloped.clone(),
            ]
            .concat(),
        );
        assert!(!is_plain_signed_data(&after_explicit));
        // After the SignedData, inside the [0] field.
        let after_signed = tlv(
            SEQUENCE,
            &[
                tlv(OID, ID_SIGNED_DATA),
                tlv(EXPLICIT_0, &[signed, enveloped].concat()),
            ]
            .concat(),
        );
        assert!(!is_plain_signed_data(&after_signed));
    }

    #[test]
    fn indefinite_lengths_are_walked_exactly() {
        let eoc = [0x00, 0x00];
        let indefinite = |tag: u8, contents: &[u8]| [&[tag, 0x80][..], contents, &eoc].concat();
        let encapsulated = |inner: &[u8]| indefinite(SEQUENCE, &tlv(OID, inner));
        let info = |inner: &[u8]| {
            let signed = indefinite(
                SEQUENCE,
                &[
                    tlv(INTEGER, &[1]),
                    indefinite(SET, &tlv(SEQUENCE, &[])),
                    encapsulated(inner),
                ]
                .concat(),
            );
            indefinite(
                SEQUENCE,
                &[tlv(OID, ID_SIGNED_DATA), indefinite(EXPLICIT_0, &signed)].concat(),
            )
        };
        assert!(is_plain_signed_data(&info(ID_DATA)));
        assert!(!is_plain_signed_data(&info(ID_ENVELOPED_DATA)));
        // A primitive element cannot use indefinite length.
        assert!(!is_plain_signed_data(&[0x30, 0x80, 0x06, 0x80, 0x00, 0x00]));
    }

    #[test]
    fn detached_signed_data_rejects_enveloped_and_embedded_content() {
        assert!(is_detached_signed_data(&signed_data(ID_DATA)));
        assert!(!is_detached_signed_data(&signed_data(ID_ENVELOPED_DATA)));
        // SignedData carrying embedded eContent [0] EXPLICIT OCTET STRING.
        let encapsulated = tlv(
            SEQUENCE,
            &[tlv(OID, ID_DATA), tlv(EXPLICIT_0, &tlv(0x04, b"Hello"))].concat(),
        );
        let signed = tlv(
            SEQUENCE,
            &[
                tlv(INTEGER, &[1]),
                tlv(SET, &[]),
                encapsulated,
                tlv(SET, &[]),
            ]
            .concat(),
        );
        let attached = tlv(
            SEQUENCE,
            &[tlv(OID, ID_SIGNED_DATA), tlv(EXPLICIT_0, &signed)].concat(),
        );
        assert!(is_plain_signed_data(&attached));
        assert!(!is_detached_signed_data(&attached));
    }
}
