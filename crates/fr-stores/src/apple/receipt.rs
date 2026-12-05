//! StoreKit 1 app receipts: the base64 PKCS#7 `SignedData` an older SDK posts as `fetch_token`.
//!
//! Ported from `apps/server/src/stores/apple/receipt.ts` and the small BER/DER reader of
//! `asn1.ts`. The PKCS#7 signature is not checked here, exactly like the TypeScript: the receipt
//! adapter decides when a parsed receipt is trusted (with an In-App Purchase key the receipt only
//! names a transaction and the App Store Server API is the source of truth; without one the receipt
//! is refused unless `allow_unsigned_receipts` is set for development).

use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use chrono::{DateTime, NaiveDateTime, Utc};

/// Why bytes are not an App Store receipt (`Asn1Error` in the TypeScript).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ReceiptError(pub String);

fn error(message: &str) -> ReceiptError {
    ReceiptError(message.to_owned())
}

/// One in-app purchase record of a StoreKit 1 app receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptInApp {
    pub product_id: String,
    pub transaction_id: String,
    pub original_transaction_id: String,
    pub quantity: u64,
    pub purchase_date: DateTime<Utc>,
    pub original_purchase_date: Option<DateTime<Utc>>,
    pub expires_date: Option<DateTime<Utc>>,
    pub cancellation_date: Option<DateTime<Utc>>,
    pub is_trial_period: bool,
    pub is_in_intro_offer_period: bool,
}

/// A parsed StoreKit 1 app receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppReceipt {
    /// `Production`, `ProductionSandbox` or `Xcode` (attribute 0; absent in very old receipts).
    pub environment: Option<String>,
    pub bundle_id: String,
    pub application_version: Option<String>,
    pub original_application_version: Option<String>,
    pub in_app: Vec<ReceiptInApp>,
}

// ---- A small BER/DER reader (`asn1.ts`) ----------------------------------------------------------

const TAG_INTEGER: u32 = 2;
const TAG_OID: u32 = 6;
const TAG_SEQUENCE: u32 = 16;
const TAG_SET: u32 = 17;
const MAX_DEPTH: usize = 32;
const OID_SIGNED_DATA: &str = "1.2.840.113549.1.7.2";

/// One element: its tag, whether it is constructed, its content and its children.
#[derive(Debug, Clone)]
struct Asn1<'a> {
    tag: u32,
    constructed: bool,
    value: &'a [u8],
    children: Vec<Asn1<'a>>,
}

fn read(
    buf: &[u8],
    mut pos: usize,
    end: usize,
    depth: usize,
) -> Result<(Asn1<'_>, usize), ReceiptError> {
    if depth > MAX_DEPTH {
        return Err(error("ASN.1 nesting too deep"));
    }
    if pos >= end {
        return Err(error("Unexpected end of ASN.1 data"));
    }
    let first = buf[pos];
    pos += 1;
    let constructed = first & 0x20 != 0;
    let mut tag = u32::from(first & 0x1f);
    if tag == 0x1f {
        tag = 0;
        loop {
            if pos >= end {
                return Err(error("Truncated ASN.1 tag"));
            }
            let byte = buf[pos];
            pos += 1;
            tag = tag.wrapping_mul(128).wrapping_add(u32::from(byte & 0x7f));
            if byte & 0x80 == 0 {
                break;
            }
        }
    }
    if pos >= end {
        return Err(error("Truncated ASN.1 length"));
    }
    let length_byte = buf[pos];
    pos += 1;
    let mut children = Vec::new();
    if length_byte == 0x80 {
        // Indefinite length (BER): children until an end-of-contents marker.
        if !constructed {
            return Err(error("Indefinite length on a primitive ASN.1 element"));
        }
        let content_start = pos;
        loop {
            if pos + 1 >= end {
                return Err(error("Missing ASN.1 end-of-contents"));
            }
            if buf[pos] == 0 && buf[pos + 1] == 0 {
                break;
            }
            let (node, next) = read(buf, pos, end, depth + 1)?;
            children.push(node);
            pos = next;
        }
        let value = &buf[content_start..pos];
        return Ok((
            Asn1 {
                tag,
                constructed,
                value,
                children,
            },
            pos + 2,
        ));
    }
    let mut length = usize::from(length_byte);
    if length_byte & 0x80 != 0 {
        let count = usize::from(length_byte & 0x7f);
        if count > 4 {
            return Err(error("ASN.1 length too large"));
        }
        length = 0;
        for _ in 0..count {
            if pos >= end {
                return Err(error("Truncated ASN.1 length"));
            }
            length = length * 256 + usize::from(buf[pos]);
            pos += 1;
        }
    }
    if pos + length > end {
        return Err(error("ASN.1 length exceeds the data"));
    }
    let value = &buf[pos..pos + length];
    if constructed {
        let mut cursor = pos;
        while cursor < pos + length {
            let (node, next) = read(buf, cursor, pos + length, depth + 1)?;
            children.push(node);
            cursor = next;
        }
    }
    Ok((
        Asn1 {
            tag,
            constructed,
            value,
            children,
        },
        pos + length,
    ))
}

/// Parses one element from the start of `buf`; trailing bytes are ignored.
fn parse(buf: &[u8]) -> Result<Asn1<'_>, ReceiptError> {
    read(buf, 0, buf.len(), 0).map(|(node, _)| node)
}

fn child<'n, 'a>(node: &'n Asn1<'a>, index: usize) -> Result<&'n Asn1<'a>, ReceiptError> {
    node.children
        .get(index)
        .ok_or_else(|| error("Unexpected ASN.1 structure"))
}

fn oid(node: &Asn1<'_>) -> Result<String, ReceiptError> {
    if node.tag != TAG_OID {
        return Err(error("Expected an OID"));
    }
    let value = node.value;
    let Some(first) = value.first() else {
        return Err(error("Empty OID"));
    };
    let mut parts = vec![u64::from(first / 40), u64::from(first % 40)];
    let mut acc: u64 = 0;
    for byte in &value[1..] {
        acc = acc.wrapping_mul(128).wrapping_add(u64::from(byte & 0x7f));
        if byte & 0x80 == 0 {
            parts.push(acc);
            acc = 0;
        }
    }
    Ok(parts
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join("."))
}

/// A small non-negative INTEGER (receipt fields, versions).
fn int(node: &Asn1<'_>) -> Result<u64, ReceiptError> {
    if node.tag != TAG_INTEGER {
        return Err(error("Expected an INTEGER"));
    }
    Ok(node.value.iter().fold(0u64, |acc, byte| {
        acc.wrapping_mul(256).wrapping_add(u64::from(*byte))
    }))
}

/// The content of an OCTET STRING (or any element), joining the pieces of a constructed one.
fn octets(node: &Asn1<'_>) -> Vec<u8> {
    if !node.constructed {
        return node.value.to_vec();
    }
    node.children.iter().flat_map(octets).collect()
}

fn text(node: &Asn1<'_>) -> String {
    String::from_utf8_lossy(&octets(node)).into_owned()
}

/// `base64ToBytes`: whitespace dropped, the URL-safe alphabet accepted, padding optional.
pub fn base64_to_bytes(input: &str) -> Result<Vec<u8>, ReceiptError> {
    let clean: String = input
        .chars()
        .filter(|character| !character.is_whitespace())
        .map(|character| match character {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .collect();
    let body = clean.trim_end_matches('=');
    let padding = clean.len() - body.len();
    if padding > 2
        || !body
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/')
    {
        return Err(error("Not base64"));
    }
    // `atob` accepts non-zero trailing bits and a missing padding; a length of 4n + 1 is an error.
    let engine = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    engine.decode(body).map_err(|_| error("Not base64"))
}

// ---- The receipt (`receipt.ts`) ------------------------------------------------------------------

/// Receipt attribute `SEQUENCE { type INTEGER, version INTEGER, value OCTET STRING }` as
/// `(type, value)`.
fn attributes(set: &Asn1<'_>) -> Result<Vec<(u64, Vec<u8>)>, ReceiptError> {
    if set.tag != TAG_SET {
        return Err(error("Receipt payload is not a SET"));
    }
    set.children
        .iter()
        .filter(|attribute| attribute.tag == TAG_SEQUENCE && attribute.children.len() >= 3)
        .map(|attribute| Ok((int(child(attribute, 0)?)?, octets(child(attribute, 2)?))))
        .collect()
}

/// Attribute values are themselves DER (UTF8String, IA5String or INTEGER).
fn string_value(value: &[u8]) -> Result<String, ReceiptError> {
    Ok(text(&parse(value)?))
}

fn number_value(value: &[u8]) -> Result<u64, ReceiptError> {
    int(&parse(value)?)
}

/// `new Date(s.replace(/ Etc\/GMT$/, "Z"))`, `null` for an empty or unparseable date.
fn date_value(value: &[u8]) -> Result<Option<DateTime<Utc>>, ReceiptError> {
    let text = string_value(value)?;
    if text.is_empty() {
        return Ok(None);
    }
    let text = match text.strip_suffix(" Etc/GMT") {
        Some(rest) => format!("{rest}Z"),
        None => text,
    };
    if let Ok(date) = DateTime::parse_from_rfc3339(&text) {
        return Ok(Some(date.with_timezone(&Utc)));
    }
    for format in [
        "%Y-%m-%d %H:%M:%SZ",
        "%Y-%m-%dT%H:%M:%SZ",
        "%Y-%m-%d %H:%M:%S%.fZ",
    ] {
        if let Ok(date) = NaiveDateTime::parse_from_str(&text, format) {
            return Ok(Some(date.and_utc()));
        }
    }
    Ok(None)
}

fn in_app(value: &[u8]) -> Result<ReceiptInApp, ReceiptError> {
    let mut quantity = 1;
    let mut product_id = None;
    let mut transaction_id = None;
    let mut purchase_date = None;
    let mut original_transaction_id = None;
    let mut original_purchase_date = None;
    let mut expires_date = None;
    let mut cancellation_date = None;
    let mut is_trial_period = false;
    let mut is_in_intro_offer_period = false;
    for (kind, value) in attributes(&parse(value)?)? {
        match kind {
            1701 => quantity = number_value(&value)?,
            1702 => product_id = Some(string_value(&value)?),
            1703 => transaction_id = Some(string_value(&value)?),
            1704 => purchase_date = date_value(&value)?,
            1705 => original_transaction_id = Some(string_value(&value)?),
            1706 => original_purchase_date = date_value(&value)?,
            1708 => expires_date = date_value(&value)?,
            1712 => cancellation_date = date_value(&value)?,
            1713 => is_trial_period = number_value(&value)? == 1,
            1719 => is_in_intro_offer_period = number_value(&value)? == 1,
            _ => {}
        }
    }
    let (Some(product_id), Some(transaction_id), Some(purchase_date)) = (
        product_id.filter(|id| !id.is_empty()),
        transaction_id.filter(|id| !id.is_empty()),
        purchase_date,
    ) else {
        return Err(error("In-app record is missing required fields"));
    };
    let original_transaction_id = original_transaction_id
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| transaction_id.clone());
    Ok(ReceiptInApp {
        product_id,
        transaction_id,
        original_transaction_id,
        quantity,
        purchase_date,
        original_purchase_date,
        expires_date,
        cancellation_date,
        is_trial_period,
        is_in_intro_offer_period,
    })
}

/// `parseAppReceipt`: a base64-decoded StoreKit 1 app receipt, a PKCS#7 `SignedData` whose content is
/// a SET of receipt attributes. The PKCS#7 signature is not checked.
pub fn parse_app_receipt(der: &[u8]) -> Result<AppReceipt, ReceiptError> {
    let content_info = parse(der)?;
    if content_info.tag != TAG_SEQUENCE || oid(child(&content_info, 0)?)? != OID_SIGNED_DATA {
        return Err(error("Not a PKCS#7 signed receipt"));
    }
    let signed_data = child(child(&content_info, 1)?, 0)?;
    let encapsulated = signed_data
        .children
        .iter()
        .enumerate()
        .find(|(index, node)| {
            *index > 0
                && node.tag == TAG_SEQUENCE
                && node
                    .children
                    .first()
                    .is_some_and(|first| first.tag == TAG_OID)
        })
        .map(|(_, node)| node);
    let Some(content) = encapsulated.and_then(|node| node.children.get(1)) else {
        return Err(error("The receipt has no content"));
    };
    let payload_bytes = octets(child(content, 0)?);
    let payload = parse(&payload_bytes)?;
    let mut receipt = AppReceipt {
        environment: None,
        bundle_id: String::new(),
        application_version: None,
        original_application_version: None,
        in_app: Vec::new(),
    };
    for (kind, value) in attributes(&payload)? {
        match kind {
            0 => receipt.environment = Some(string_value(&value)?),
            2 => receipt.bundle_id = string_value(&value)?,
            3 => receipt.application_version = Some(string_value(&value)?),
            17 => receipt.in_app.push(in_app(&value)?),
            19 => receipt.original_application_version = Some(string_value(&value)?),
            _ => {}
        }
    }
    if receipt.bundle_id.is_empty() {
        return Err(error("The receipt has no bundle id"));
    }
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        let length = content.len();
        if length < 128 {
            out.push(length as u8);
        } else {
            let bytes: Vec<u8> = length
                .to_be_bytes()
                .into_iter()
                .skip_while(|byte| *byte == 0)
                .collect();
            out.push(0x80 | bytes.len() as u8);
            out.extend(bytes);
        }
        out.extend_from_slice(content);
        out
    }

    fn int_der(value: u64) -> Vec<u8> {
        let mut bytes: Vec<u8> = value
            .to_be_bytes()
            .into_iter()
            .skip_while(|byte| *byte == 0)
            .collect();
        if bytes.first().is_none_or(|byte| byte & 0x80 != 0) {
            bytes.insert(0, 0);
        }
        tlv(0x02, &bytes)
    }

    fn attr(kind: u64, value: Vec<u8>) -> Vec<u8> {
        tlv(
            0x30,
            &[int_der(kind), int_der(1), tlv(0x04, &value)].concat(),
        )
    }

    fn utf8(text: &str) -> Vec<u8> {
        tlv(0x0c, text.as_bytes())
    }

    fn ia5(text: &str) -> Vec<u8> {
        tlv(0x16, text.as_bytes())
    }

    fn receipt(environment: &str) -> Vec<u8> {
        let item = tlv(
            0x31,
            &[
                attr(1701, int_der(1)),
                attr(1702, utf8("pro_monthly")),
                attr(1703, utf8("1000000002")),
                attr(1705, utf8("1000000001")),
                attr(1704, ia5("2026-08-08T12:00:00Z")),
                attr(1706, ia5("2026-08-01T12:00:00Z")),
                attr(1708, ia5("2026-09-08T12:00:00Z")),
                attr(1712, ia5("")),
                attr(1713, int_der(0)),
                attr(1719, int_der(1)),
            ]
            .concat(),
        );
        let payload = tlv(
            0x31,
            &[
                attr(0, utf8(environment)),
                attr(2, utf8("com.example.scanner")),
                attr(3, utf8("42")),
                attr(19, utf8("1.0")),
                attr(17, item),
            ]
            .concat(),
        );
        // 1.2.840.113549.1.7.1 and 1.2.840.113549.1.7.2.
        let data_oid = tlv(
            0x06,
            &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01],
        );
        let signed_oid = tlv(
            0x06,
            &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02],
        );
        let signed_data = tlv(
            0x30,
            &[
                int_der(1),
                tlv(0x31, &[]),
                tlv(0x30, &[data_oid, tlv(0xa0, &tlv(0x04, &payload))].concat()),
                tlv(0x31, &[]),
            ]
            .concat(),
        );
        tlv(0x30, &[signed_oid, tlv(0xa0, &signed_data)].concat())
    }

    #[test]
    fn parses_the_bundle_versions_environment_and_in_app_records() {
        let parsed = parse_app_receipt(&receipt("ProductionSandbox")).expect("a receipt");
        assert_eq!(parsed.environment.as_deref(), Some("ProductionSandbox"));
        assert_eq!(parsed.bundle_id, "com.example.scanner");
        assert_eq!(parsed.application_version.as_deref(), Some("42"));
        assert_eq!(parsed.original_application_version.as_deref(), Some("1.0"));
        assert_eq!(parsed.in_app.len(), 1);
        let item = &parsed.in_app[0];
        assert_eq!(item.product_id, "pro_monthly");
        assert_eq!(item.transaction_id, "1000000002");
        assert_eq!(item.original_transaction_id, "1000000001");
        assert_eq!(item.purchase_date.to_rfc3339(), "2026-08-08T12:00:00+00:00");
        assert_eq!(
            item.original_purchase_date.map(|date| date.to_rfc3339()),
            Some("2026-08-01T12:00:00+00:00".to_owned())
        );
        assert_eq!(item.cancellation_date, None);
        assert!(!item.is_trial_period);
        assert!(item.is_in_intro_offer_period);
    }

    #[test]
    fn bytes_that_are_not_a_receipt_fail() {
        assert!(parse_app_receipt(b"an awesome receipt").is_err());
        assert!(parse_app_receipt(&[]).is_err());
    }

    #[test]
    fn base64_is_lenient_like_atob() {
        assert_eq!(base64_to_bytes("YW4g\nYXdl").unwrap(), b"an awe");
        assert_eq!(base64_to_bytes("_-8").unwrap(), vec![0xff, 0xef]);
        assert!(base64_to_bytes("not a receipt!!").is_err());
        assert!(base64_to_bytes("abcde").is_err());
    }
}
