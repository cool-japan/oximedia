//! Walk through an XML document by element path, shared by the ASSETMAP, PKL and CPL parsers.
//!
//! The parsers used to compare raw names (`cc:MainImageSequence` was not recognised) and ignored where an
//! element stands (the `Id` of an essence descriptor replaced the `Id` of the composition). Here every
//! element comes with the local names of all its ancestors, and its text with references resolved.

use crate::{ImfError, ImfResult};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use std::io::BufRead;
use uuid::Uuid;

/// One step of the walk. The path holds local names from the root to the element itself.
pub(crate) enum Step<'a> {
    /// An element begins.
    Start(&'a [&'a str], &'a BytesStart<'a>),
    /// An element ends; the text is what stands directly before its end tag, trimmed.
    End(&'a [&'a str], &'a str),
}

/// Walk through the document and call `visit` for the start and the end of each element.
pub(crate) fn walk<R: BufRead>(
    reader: R,
    mut visit: impl FnMut(Step<'_>) -> ImfResult<()>,
) -> ImfResult<()> {
    let mut xml = Reader::from_reader(reader);
    xml.config_mut().expand_empty_elements = true;
    let mut buf = Vec::new();
    let mut path: Vec<String> = Vec::new();
    let mut text = String::new();
    let fail = |e: &dyn std::fmt::Display| ImfError::XmlError(format!("XML parse error: {e}"));
    loop {
        buf.clear();
        match xml.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                path.push(String::from_utf8_lossy(e.local_name().as_ref()).into_owned());
                text.clear();
                let names: Vec<&str> = path.iter().map(String::as_str).collect();
                visit(Step::Start(&names, &e))?;
            }
            Ok(Event::End(_)) => {
                let names: Vec<&str> = path.iter().map(String::as_str).collect();
                visit(Step::End(&names, text.trim()))?;
                path.pop();
                text.clear();
            }
            Ok(Event::Text(e)) => text.push_str(&e.decode().map_err(|e| fail(&e))?),
            Ok(Event::CData(e)) => text.push_str(&e.decode().map_err(|e| fail(&e))?),
            Ok(Event::GeneralRef(e)) => {
                let name = e.decode().map_err(|e| fail(&e))?;
                let resolved = quick_xml::escape::unescape(&format!("&{name};"))
                    .map_err(|e| fail(&e))?
                    .into_owned();
                text.push_str(&resolved);
            }
            Ok(Event::Eof) => {
                return if path.is_empty() {
                    Ok(())
                } else {
                    Err(ImfError::XmlError(format!(
                        "XML parse error: the document ends inside {}",
                        path.join("/")
                    )))
                };
            }
            Ok(_) => {}
            Err(e) => return Err(fail(&e)),
        }
    }
}

/// Parse an identifier written as `urn:uuid:…` or as a bare UUID.
pub(crate) fn parse_uuid(s: &str) -> ImfResult<Uuid> {
    let s = s.trim();
    Uuid::parse_str(s.strip_prefix("urn:uuid:").unwrap_or(s))
        .map_err(|e| ImfError::InvalidUuid(e.to_string()))
}

/// Parse an `IssueDate`.
pub(crate) fn parse_date(s: &str) -> ImfResult<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&chrono::Utc))
        .map_err(|e| ImfError::InvalidStructure(format!("Invalid IssueDate: {e}")))
}

/// Parse a number; `what` names the element in the error.
pub(crate) fn parse_number<T: std::str::FromStr>(s: &str, what: &str) -> ImfResult<T> {
    s.parse()
        .map_err(|_| ImfError::InvalidStructure(format!("Invalid {what}")))
}
