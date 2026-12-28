//! Packing List (PKL) - SMPTE ST 429-8
//!
//! The PKL provides a complete inventory of all assets in an IMF package,
//! including their checksums for integrity verification.

use crate::xml_walk::{parse_date, parse_number, parse_uuid, walk, Step};
use crate::{ImfError, ImfResult};
use chrono::{DateTime, Utc};
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use quick_xml::Writer;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};
use std::path::Path;
use uuid::Uuid;

/// Hash algorithm used for asset verification
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HashAlgorithm {
    /// SHA-1 (160-bit)
    Sha1,
    /// MD5 (128-bit)
    Md5,
    /// SHA-256 (256-bit)
    Sha256,
}

impl HashAlgorithm {
    /// Get the algorithm name as string
    pub fn as_str(&self) -> &str {
        match self {
            Self::Sha1 => "SHA-1",
            Self::Md5 => "MD5",
            Self::Sha256 => "SHA-256",
        }
    }

    /// Identifier for the `HashAlgorithm` element of a packing list (XML Signature `DigestMethod`).
    pub fn uri(&self) -> &'static str {
        match self {
            Self::Sha1 => "http://www.w3.org/2000/09/xmldsig#sha1",
            Self::Md5 => "http://www.w3.org/2001/04/xmldsig-more#md5",
            Self::Sha256 => "http://www.w3.org/2001/04/xmlenc#sha256",
        }
    }

    /// Length of the digest in bytes.
    pub fn digest_len(&self) -> usize {
        match self {
            Self::Sha1 => 20,
            Self::Md5 => 16,
            Self::Sha256 => 32,
        }
    }

    /// Bring a hash value to lower-case hexadecimal digits, the form used throughout this crate.
    ///
    /// Packing lists carry the digest as Base64 (`xs:base64Binary`); hexadecimal digits are taken too.
    /// `None` if the text is neither or has the wrong length for the algorithm.
    pub fn normalize(&self, value: &str) -> Option<String> {
        use base64::Engine as _;
        let value: String = value.chars().filter(|c| !c.is_whitespace()).collect();
        if value.len() == 2 * self.digest_len() && value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(value.to_ascii_lowercase());
        }
        let digest = base64::engine::general_purpose::STANDARD
            .decode(value)
            .ok()?;
        (digest.len() == self.digest_len()).then(|| hex::encode(digest))
    }

    /// Parse algorithm from string
    pub fn from_str(s: &str) -> ImfResult<Self> {
        match s {
            "SHA-1" | "sha1" | "SHA1" | "http://www.w3.org/2000/09/xmldsig#sha1" => Ok(Self::Sha1),
            "MD5" | "md5" | "http://www.w3.org/2001/04/xmldsig-more#md5" => Ok(Self::Md5),
            "SHA-256" | "sha256" | "SHA256" | "http://www.w3.org/2001/04/xmlenc#sha256" => {
                Ok(Self::Sha256)
            }
            _ => Err(ImfError::InvalidStructure(format!(
                "Unknown hash algorithm: {s}"
            ))),
        }
    }

    /// Calculate hash of a file
    pub fn hash_file(&self, path: &Path) -> ImfResult<String> {
        fn digest<D: sha2::Digest>(path: &Path) -> ImfResult<String> {
            use std::io::Read;
            let mut file = std::fs::File::open(path)?;
            let mut buffer = vec![0; 1 << 16];
            let mut hasher = D::new();
            loop {
                let count = file.read(&mut buffer)?;
                if count == 0 {
                    return Ok(hex::encode(hasher.finalize().as_slice()));
                }
                hasher.update(&buffer[..count]);
            }
        }
        match self {
            Self::Sha1 => digest::<sha1::Sha1>(path),
            Self::Md5 => digest::<md5::Md5>(path),
            Self::Sha256 => digest::<sha2::Sha256>(path),
        }
    }

    /// Verify hash of a file; the expected value may be Base64 or hexadecimal
    pub fn verify_file(&self, path: &Path, expected_hash: &str) -> ImfResult<bool> {
        let actual_hash = self.hash_file(path)?;
        Ok(self.normalize(expected_hash).as_deref() == Some(actual_hash.as_str()))
    }
}

/// Asset in a packing list
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    id: Uuid,
    annotation: Option<String>,
    hash: String,
    hash_algorithm: HashAlgorithm,
    size: u64,
    asset_type: String,
    original_filename: Option<String>,
}

impl Asset {
    /// Create a new asset
    pub fn new(
        id: Uuid,
        hash: String,
        hash_algorithm: HashAlgorithm,
        size: u64,
        asset_type: String,
    ) -> Self {
        Self {
            id,
            annotation: None,
            hash,
            hash_algorithm,
            size,
            asset_type,
            original_filename: None,
        }
    }

    /// The digest in the form a packing list carries it: Base64.
    ///
    /// A value that is no digest of the algorithm is returned as it is.
    pub fn hash_base64(&self) -> String {
        use base64::Engine as _;
        self.hash_algorithm
            .normalize(&self.hash)
            .and_then(|digits| hex::decode(digits).ok())
            .map_or_else(
                || self.hash.clone(),
                |digest| base64::engine::general_purpose::STANDARD.encode(digest),
            )
    }

    /// Create asset from file
    pub fn from_file(
        id: Uuid,
        path: &Path,
        hash_algorithm: HashAlgorithm,
        asset_type: String,
    ) -> ImfResult<Self> {
        let metadata = std::fs::metadata(path)?;
        let size = metadata.len();
        let hash = hash_algorithm.hash_file(path)?;

        let mut asset = Self::new(id, hash, hash_algorithm, size, asset_type);

        if let Some(filename) = path.file_name() {
            asset.original_filename = Some(filename.to_string_lossy().to_string());
        }

        Ok(asset)
    }

    /// Get the asset ID
    pub fn id(&self) -> Uuid {
        self.id
    }

    /// Get the annotation
    pub fn annotation(&self) -> Option<&str> {
        self.annotation.as_deref()
    }

    /// Set annotation
    pub fn set_annotation(&mut self, annotation: String) {
        self.annotation = Some(annotation);
    }

    /// Get the hash
    pub fn hash(&self) -> &str {
        &self.hash
    }

    /// Get the hash algorithm
    pub fn hash_algorithm(&self) -> HashAlgorithm {
        self.hash_algorithm
    }

    /// Get the size in bytes
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Get the asset type
    pub fn asset_type(&self) -> &str {
        &self.asset_type
    }

    /// Get the original filename
    pub fn original_filename(&self) -> Option<&str> {
        self.original_filename.as_deref()
    }

    /// Verify asset hash against a file
    pub fn verify(&self, path: &Path) -> ImfResult<bool> {
        // Check size first (faster)
        let metadata = std::fs::metadata(path)?;
        if metadata.len() != self.size {
            return Ok(false);
        }

        // Verify hash
        self.hash_algorithm.verify_file(path, &self.hash)
    }

    /// Set original filename
    pub fn with_original_filename(mut self, filename: String) -> Self {
        self.original_filename = Some(filename);
        self
    }
}

/// Packing List (PKL) - SMPTE ST 429-8
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackingList {
    id: Uuid,
    annotation: Option<String>,
    issue_date: DateTime<Utc>,
    issuer: Option<String>,
    creator: Option<String>,
    icon_id: Option<Uuid>,
    group_id: Option<Uuid>,
    assets: Vec<Asset>,
}

impl PackingList {
    /// Create a new packing list
    pub fn new(id: Uuid) -> Self {
        Self {
            id,
            annotation: None,
            issue_date: Utc::now(),
            issuer: None,
            creator: None,
            icon_id: None,
            group_id: None,
            assets: Vec::new(),
        }
    }

    /// Get the PKL ID
    pub fn id(&self) -> Uuid {
        self.id
    }

    /// Get the annotation
    pub fn annotation(&self) -> Option<&str> {
        self.annotation.as_deref()
    }

    /// Set annotation
    pub fn set_annotation(&mut self, annotation: String) {
        self.annotation = Some(annotation);
    }

    /// Get the issue date
    pub fn issue_date(&self) -> DateTime<Utc> {
        self.issue_date
    }

    /// Set issue date
    pub fn set_issue_date(&mut self, date: DateTime<Utc>) {
        self.issue_date = date;
    }

    /// Get the issuer
    pub fn issuer(&self) -> Option<&str> {
        self.issuer.as_deref()
    }

    /// Set issuer
    pub fn set_issuer(&mut self, issuer: String) {
        self.issuer = Some(issuer);
    }

    /// Get the creator
    pub fn creator(&self) -> Option<&str> {
        self.creator.as_deref()
    }

    /// Set creator
    pub fn set_creator(&mut self, creator: String) {
        self.creator = Some(creator);
    }

    /// Get the icon ID
    pub fn icon_id(&self) -> Option<Uuid> {
        self.icon_id
    }

    /// Set icon ID
    pub fn set_icon_id(&mut self, id: Uuid) {
        self.icon_id = Some(id);
    }

    /// Get the group ID
    pub fn group_id(&self) -> Option<Uuid> {
        self.group_id
    }

    /// Set group ID
    pub fn set_group_id(&mut self, id: Uuid) {
        self.group_id = Some(id);
    }

    /// Get the assets
    pub fn assets(&self) -> &[Asset] {
        &self.assets
    }

    /// Add an asset
    pub fn add_asset(&mut self, asset: Asset) {
        self.assets.push(asset);
    }

    /// Find an asset by ID
    pub fn find_asset(&self, id: Uuid) -> Option<&Asset> {
        self.assets.iter().find(|a| a.id == id)
    }

    /// Remove an asset by ID
    pub fn remove_asset(&mut self, id: Uuid) -> Option<Asset> {
        if let Some(pos) = self.assets.iter().position(|a| a.id == id) {
            Some(self.assets.remove(pos))
        } else {
            None
        }
    }

    /// Get total size of all assets
    pub fn total_size(&self) -> u64 {
        self.assets.iter().map(|a| a.size).sum()
    }

    /// Parse PKL from XML
    pub fn from_xml<R: BufRead>(reader: R) -> ImfResult<Self> {
        PklParser::parse(reader)
    }

    /// Write PKL to XML
    pub fn to_xml<W: Write>(&self, writer: W) -> ImfResult<()> {
        PklWriter::write(self, writer)
    }
}

/// PKL XML parser
struct PklParser;

impl PklParser {
    fn parse<R: BufRead>(reader: R) -> ImfResult<PackingList> {
        #[derive(Default)]
        struct Draft {
            id: Option<Uuid>,
            annotation: Option<String>,
            hash: Option<String>,
            algorithm: Option<HashAlgorithm>,
            size: Option<u64>,
            asset_type: Option<String>,
            filename: Option<String>,
        }
        fn need<T>(value: Option<T>, what: &str) -> ImfResult<T> {
            value.ok_or_else(|| ImfError::MissingElement(what.to_string()))
        }

        let mut id = None;
        let mut annotation = None;
        let mut issue_date = None;
        let mut issuer = None;
        let mut creator = None;
        let mut icon_id = None;
        let mut group_id = None;
        let mut assets: Vec<Asset> = Vec::new();
        let mut draft = Draft::default();

        walk(reader, |step| {
            match step {
                Step::Start(["PackingList", "AssetList", "Asset"], _) => draft = Draft::default(),
                // `HashAlgorithm Algorithm="…"` is what the schema has; `Hash algorithm="…"` is what
                // earlier versions of this crate wrote.
                Step::Start(
                    ["PackingList", "AssetList", "Asset", "HashAlgorithm" | "Hash"],
                    element,
                ) => {
                    for attribute in element.attributes().flatten() {
                        if attribute
                            .key
                            .local_name()
                            .as_ref()
                            .eq_ignore_ascii_case(b"algorithm")
                        {
                            let name = String::from_utf8_lossy(&attribute.value);
                            draft.algorithm = Some(HashAlgorithm::from_str(name.trim())?);
                        }
                    }
                }
                Step::Start(..) => {}
                Step::End(["PackingList", "AssetList", "Asset"], _) => {
                    let draft = std::mem::take(&mut draft);
                    // Without an algorithm the digest is SHA-1.
                    let algorithm = draft.algorithm.unwrap_or(HashAlgorithm::Sha1);
                    let written = need(draft.hash, "Asset Hash")?;
                    let hash = algorithm.normalize(&written).ok_or_else(|| {
                        ImfError::InvalidStructure(format!(
                            "Hash {written} is not a {} digest",
                            algorithm.as_str()
                        ))
                    })?;
                    let mut asset = Asset::new(
                        need(draft.id, "Asset Id")?,
                        hash,
                        algorithm,
                        need(draft.size, "Asset Size")?,
                        need(draft.asset_type, "Asset Type")?,
                    );
                    asset.annotation = draft.annotation;
                    asset.original_filename = draft.filename;
                    assets.push(asset);
                }
                Step::End(["PackingList", "AssetList", "Asset", name], text) => match *name {
                    "Id" => draft.id = Some(parse_uuid(text)?),
                    "AnnotationText" | "Annotation" => draft.annotation = Some(text.to_string()),
                    "Hash" => draft.hash = Some(text.to_string()),
                    "Size" => draft.size = Some(parse_number(text, "size")?),
                    "Type" => draft.asset_type = Some(text.to_string()),
                    "OriginalFileName" => draft.filename = Some(text.to_string()),
                    _ => {}
                },
                Step::End(["PackingList", name], text) => match *name {
                    "Id" => id = Some(parse_uuid(text)?),
                    "AnnotationText" | "Annotation" => annotation = Some(text.to_string()),
                    "IssueDate" => issue_date = Some(parse_date(text)?),
                    "Issuer" => issuer = Some(text.to_string()),
                    "Creator" => creator = Some(text.to_string()),
                    "IconId" => icon_id = Some(parse_uuid(text)?),
                    "GroupId" => group_id = Some(parse_uuid(text)?),
                    _ => {}
                },
                Step::End(..) => {}
            }
            Ok(())
        })?;

        Ok(PackingList {
            id: need(id, "Id")?,
            annotation,
            issue_date: issue_date.unwrap_or_else(Utc::now),
            issuer,
            creator,
            icon_id,
            group_id,
            assets,
        })
    }
}

/// PKL XML writer
struct PklWriter;

impl PklWriter {
    fn write<W: Write>(pkl: &PackingList, writer: W) -> ImfResult<()> {
        let mut xml_writer = Writer::new_with_indent(writer, b' ', 2);

        // XML declaration
        xml_writer
            .write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))
            .map_err(|e| ImfError::XmlError(format!("Write error: {e}")))?;

        // Root element
        let mut root = BytesStart::new("PackingList");
        root.push_attribute(("xmlns", "http://www.smpte-ra.org/schemas/2067-2/2016/PKL"));
        xml_writer
            .write_event(Event::Start(root))
            .map_err(|e| ImfError::XmlError(format!("Write error: {e}")))?;

        // Write fields
        Self::write_element(&mut xml_writer, "Id", &format!("urn:uuid:{}", pkl.id))?;

        if let Some(ref annotation) = pkl.annotation {
            Self::write_element(&mut xml_writer, "AnnotationText", annotation)?;
        }

        Self::write_element(&mut xml_writer, "IssueDate", &pkl.issue_date.to_rfc3339())?;

        if let Some(ref issuer) = pkl.issuer {
            Self::write_element(&mut xml_writer, "Issuer", issuer)?;
        }

        if let Some(ref creator) = pkl.creator {
            Self::write_element(&mut xml_writer, "Creator", creator)?;
        }

        if let Some(icon_id) = pkl.icon_id {
            Self::write_element(&mut xml_writer, "IconId", &format!("urn:uuid:{icon_id}"))?;
        }

        if let Some(group_id) = pkl.group_id {
            Self::write_element(&mut xml_writer, "GroupId", &format!("urn:uuid:{group_id}"))?;
        }

        // Assets
        Self::write_assets(&mut xml_writer, &pkl.assets)?;

        // Close root
        xml_writer
            .write_event(Event::End(BytesEnd::new("PackingList")))
            .map_err(|e| ImfError::XmlError(format!("Write error: {e}")))?;

        Ok(())
    }

    fn write_element<W: Write>(writer: &mut Writer<W>, name: &str, content: &str) -> ImfResult<()> {
        writer
            .write_event(Event::Start(BytesStart::new(name)))
            .map_err(|e| ImfError::XmlError(format!("Write error: {e}")))?;
        writer
            .write_event(Event::Text(BytesText::new(content)))
            .map_err(|e| ImfError::XmlError(format!("Write error: {e}")))?;
        writer
            .write_event(Event::End(BytesEnd::new(name)))
            .map_err(|e| ImfError::XmlError(format!("Write error: {e}")))?;
        Ok(())
    }

    fn write_assets<W: Write>(writer: &mut Writer<W>, assets: &[Asset]) -> ImfResult<()> {
        writer
            .write_event(Event::Start(BytesStart::new("AssetList")))
            .map_err(|e| ImfError::XmlError(format!("Write error: {e}")))?;

        for asset in assets {
            Self::write_asset(writer, asset)?;
        }

        writer
            .write_event(Event::End(BytesEnd::new("AssetList")))
            .map_err(|e| ImfError::XmlError(format!("Write error: {e}")))?;

        Ok(())
    }

    fn write_asset<W: Write>(writer: &mut Writer<W>, asset: &Asset) -> ImfResult<()> {
        writer
            .write_event(Event::Start(BytesStart::new("Asset")))
            .map_err(|e| ImfError::XmlError(format!("Write error: {e}")))?;

        Self::write_element(writer, "Id", &format!("urn:uuid:{}", asset.id))?;

        if let Some(ref annotation) = asset.annotation {
            Self::write_element(writer, "AnnotationText", annotation)?;
        }

        Self::write_element(writer, "Hash", &asset.hash_base64())?;
        Self::write_element(writer, "Size", &asset.size.to_string())?;
        Self::write_element(writer, "Type", &asset.asset_type)?;

        if let Some(ref filename) = asset.original_filename {
            Self::write_element(writer, "OriginalFileName", filename)?;
        }

        let mut algorithm = BytesStart::new("HashAlgorithm");
        algorithm.push_attribute(("Algorithm", asset.hash_algorithm.uri()));
        writer
            .write_event(Event::Empty(algorithm))
            .map_err(|e| ImfError::XmlError(format!("Write error: {e}")))?;

        writer
            .write_event(Event::End(BytesEnd::new("Asset")))
            .map_err(|e| ImfError::XmlError(format!("Write error: {e}")))?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hash_algorithm() {
        assert_eq!(HashAlgorithm::Sha1.as_str(), "SHA-1");
        assert_eq!(HashAlgorithm::Md5.as_str(), "MD5");

        assert_eq!(
            HashAlgorithm::from_str("SHA-1").expect("test expectation failed"),
            HashAlgorithm::Sha1
        );
        assert_eq!(
            HashAlgorithm::from_str("MD5").expect("test expectation failed"),
            HashAlgorithm::Md5
        );
    }

    #[test]
    fn test_asset_creation() {
        let asset = Asset::new(
            Uuid::new_v4(),
            "abc123".to_string(),
            HashAlgorithm::Sha1,
            1024,
            "video/mxf".to_string(),
        );

        assert_eq!(asset.hash(), "abc123");
        assert_eq!(asset.size(), 1024);
        assert_eq!(asset.hash_algorithm(), HashAlgorithm::Sha1);
    }

    #[test]
    fn test_pkl_creation() {
        let mut pkl = PackingList::new(Uuid::new_v4());
        pkl.set_creator("OxiMedia".to_string());
        pkl.set_issuer("Test Studio".to_string());

        let asset = Asset::new(
            Uuid::new_v4(),
            "abc123".to_string(),
            HashAlgorithm::Sha1,
            1024,
            "video/mxf".to_string(),
        );

        pkl.add_asset(asset);

        assert_eq!(pkl.assets().len(), 1);
        assert_eq!(pkl.total_size(), 1024);
        assert_eq!(pkl.creator(), Some("OxiMedia"));
    }
}
