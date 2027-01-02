//! Asks the storage for things, and understands what it says.

use crate::https::{Answer, Ask, Fail, Line};
use crate::win32::{hex, sha256, unix_time};

use super::address::{key_for, Place, Public};
use super::sign::{Request, Signer};

const DAY_SECS: u32 = 24 * 60 * 60;

pub struct Storage {
    place: Place,
    key_id: String,
    secret: String,
    /// The connection, while there is one.
    line: Option<Line>,
}

/// Why something did not work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// Not entered, or not like an address.
    Address,
    Bucket,
    /// Windows does not have it (any more), for instance on a new PC.
    NoSecret,
    NoConnection,
    NotSecure,
    /// A server, but not one of these.
    NotStorage,
    WrongKey,
    WrongSecret,
    NotAllowed,
    NoBucket,
    WrongClock,
    Full,
    Busy,
    /// Files with this name and all numbers that are tried.
    ManyNames,
    /// Not everybody can open files at the public address.
    NotPublic,
    /// The file on this PC.
    NoFile,
    Stopped,
    /// Something else, in the words of the storage.
    Said(String),
}

impl Problem {
    /// What to tell the user, in English.
    pub fn words(&self) -> &str {
        match self {
            Self::Address => "Check the endpoint. It's not an address.",
            Self::Bucket => "Check the name of your bucket.",
            Self::NoSecret => "Connect again in Settings > Cloud storage.",
            Self::NoConnection => "No connection to your storage. Check the endpoint and your internet.",
            Self::NotSecure => "No secure connection to your storage. Check the endpoint.",
            Self::NotStorage => "There is no S3 storage at this endpoint.",
            Self::WrongKey => "The access key ID is wrong.",
            Self::WrongSecret => "The secret key is wrong.",
            Self::NotAllowed => "This access key can't save files in this bucket.",
            Self::NoBucket => "There is no bucket with this name.",
            Self::WrongClock => "The clock of your PC is wrong. Set the time in Windows.",
            Self::Full => "Your cloud storage is full.",
            Self::Busy => "Your storage doesn't answer right now. Try again later.",
            Self::ManyNames => "Too many files with this name",
            Self::NotPublic => "Files from your bucket don't open at this address yet. It can take a few minutes.",
            Self::NoFile => "The clip can't be read.",
            Self::Stopped => "Stopped",
            Self::Said(words) => words,
        }
    }

    /// For the log. The words of the storage can have names in them that say
    /// whose it is; the code of its answer is in the log, see `send_once`.
    pub fn for_log(&self) -> String {
        match self {
            Self::Said(_) => "another reason, which was shown in the window".to_owned(),
            known => format!("{known:?}"),
        }
    }

    /// Whether it may work a moment later.
    pub(super) fn passes(&self) -> bool {
        matches!(self, Self::NoConnection | Self::Busy)
    }

    pub(super) fn in_answer(answer: &Answer) -> Self {
        let text = String::from_utf8_lossy(&answer.body);
        let code = tag(&text, "Code").unwrap_or_default();
        match (code.as_str(), answer.status) {
            ("SignatureDoesNotMatch", _) => Self::WrongSecret,
            ("InvalidAccessKeyId", _) => Self::WrongKey,
            ("RequestTimeTooSkewed", _) => Self::WrongClock,
            ("NoSuchBucket", _) => Self::NoBucket,
            ("QuotaExceeded", _) | (_, 507) => Self::Full,
            // These may come with another status, even with a yes.
            ("SlowDown" | "InternalError" | "RequestTimeout", _) | (_, 408 | 429 | 500 | 502 | 503 | 504) => Self::Busy,
            // Cloudflare says this for a key it does not know.
            ("Unauthorized", _) => Self::WrongKey,
            ("AccessDenied", _) => Self::NotAllowed,
            ("", _) => Self::NotStorage,
            _ => {
                let words = tag(&text, "Message").filter(|words| !words.trim().is_empty()).unwrap_or(code);
                Self::Said(words.trim().chars().take(160).collect())
            }
        }
    }
}

impl From<Fail> for Problem {
    fn from(fail: Fail) -> Self {
        match fail {
            Fail::Stopped => Self::Stopped,
            // What WinHTTP says about certificates and encryption.
            Fail::Windows(12037 | 12038 | 12044 | 12045 | 12157 | 12169 | 12170 | 12175 | 12179) => Self::NotSecure,
            _ => Self::NoConnection,
        }
    }
}

impl Storage {
    pub fn new(place: Place, key_id: &str, secret: &str) -> Self {
        Self { place, key_id: key_id.trim().to_owned(), secret: secret.trim().to_owned(), line: None }
    }

    /// Its region may have been put right by the storage meanwhile.
    pub fn place(&self) -> &Place {
        &self.place
    }

    /// Whether clips can be saved there: puts a tiny file into the folder and
    /// takes it away again.
    pub fn check(&mut self, folder: &str) -> Result<(), Problem> {
        self.with_a_file(folder, |storage, key, words| match storage.size_of(key)? {
            // A web page may say yes to anything. A key that cannot read is fine.
            Size::Known(size) if size != words.len() as u64 => Err(Problem::NotStorage),
            Size::Nothing => Err(Problem::NotStorage),
            Size::Known(_) | Size::Secret => Ok(()),
        })
    }

    /// Whether everybody can open what is saved there at this address.
    pub fn check_public(&mut self, folder: &str, address: &Public) -> Result<(), Problem> {
        self.with_a_file(folder, |_, key, words| match address.get(key) {
            Ok(answer) if answer.is_fine() && answer.body == words => Ok(()),
            _ => Err(Problem::NotPublic),
        })
    }

    /// Puts a tiny file there as long as it takes.
    fn with_a_file(&mut self, folder: &str, look: impl FnOnce(&mut Self, &str, &[u8]) -> Result<(), Problem>) -> Result<(), Problem> {
        const WORDS: &[u8] = b"Rewarp can save files here.";
        let key = key_for(folder, "", "rewarp-test.txt".as_ref());
        self.ask("PUT", &key, "", &[("content-type", "text/plain")], WORDS, &mut |_| true)?;
        let found = look(self, &key, WORDS);
        let _ = self.ask("DELETE", &key, "", &[], b"", &mut |_| true);
        found
    }

    /// Also true for a key that may not know.
    pub fn is_there(&mut self, key: &str) -> Result<bool, Problem> {
        Ok(self.size_of(key)? != Size::Nothing)
    }

    /// Whether the file is there. An error if this key may not open it, as its
    /// links would not either.
    pub fn can_open(&mut self, key: &str) -> Result<bool, Problem> {
        match self.size_of(key)? {
            Size::Known(_) => Ok(true),
            Size::Nothing => Ok(false),
            // Asked for a byte of it, the storage says why.
            Size::Secret => match self.ask("GET", key, "", &[("range", "bytes=0-0")], b"", &mut |_| true) {
                // Amazon also says so of a file that is not there, if the key can't list files.
                Err(Problem::NotAllowed) => Err(Problem::Said("The file is gone, or this access key can't read files.".into())),
                answer => answer.map(|_| true),
            },
        }
    }

    /// Fine as well if there is no such file.
    pub fn remove(&mut self, key: &str) -> Result<(), Problem> {
        match self.ask("DELETE", key, "", &[], b"", &mut |_| true) {
            Err(Problem::NotAllowed) => Err(Problem::Said("This access key can't delete files.".into())),
            answer => answer.map(drop),
        }
    }

    /// A link with which everybody can open this file for some days.
    pub fn link(&self, key: &str) -> Result<String, Problem> {
        let secs = super::LINK_DAYS * DAY_SECS;
        let query = self.signer().link(&self.place.host_line(), &self.place.path(key), secs).map_err(Problem::Said)?;
        Ok(format!("{}?{query}", self.place.url(key)))
    }

    fn signer(&self) -> Signer<'_> {
        Signer { key_id: &self.key_id, secret: &self.secret, region: &self.place.region, now: unix_time() }
    }

    pub(super) fn size_of(&mut self, key: &str) -> Result<Size, Problem> {
        let answer = self.send("HEAD", key, "", &[], b"", &mut |_| true)?;
        match answer.status {
            _ if answer.is_fine() => {
                let size = answer.header("content-length").and_then(|size| size.parse().ok());
                Ok(size.map_or(Size::Secret, Size::Known))
            }
            404 => Ok(Size::Nothing),
            401 | 403 => Ok(Size::Secret),
            // It has no words with it.
            _ if Problem::in_answer(&answer) == Problem::Busy => Err(Problem::Busy),
            _ => Err(Problem::NotStorage),
        }
    }

    /// Anything but a yes is a problem.
    pub(super) fn ask(&mut self, verb: &str, key: &str, query: &str, headers: &[(&str, &str)], body: &[u8], sent: &mut dyn FnMut(usize) -> bool) -> Result<Answer, Problem> {
        let answer = self.send(verb, key, query, headers, body, sent)?;
        // Putting a big file together may begin with a yes and still go wrong.
        if answer.is_fine() && !answer.body.windows(7).any(|part| part == b"<Error>") {
            Ok(answer)
        } else {
            Err(Problem::in_answer(&answer))
        }
    }

    /// Asks once more if the storage says that the bucket is somewhere else.
    fn send(&mut self, verb: &str, key: &str, query: &str, headers: &[(&str, &str)], body: &[u8], sent: &mut dyn FnMut(usize) -> bool) -> Result<Answer, Problem> {
        let answer = self.send_once(verb, key, query, headers, body, sent)?;
        if answer.is_fine() {
            return Ok(answer);
        }
        let region = answer.header("x-amz-bucket-region").map(str::to_owned);
        let region = region.or_else(|| tag(&String::from_utf8_lossy(&answer.body), "Region"));
        if region.is_some_and(|region| self.place.move_to(&region)) {
            self.line = None;
            return self.send_once(verb, key, query, headers, body, sent);
        }
        Ok(answer)
    }

    fn send_once(&mut self, verb: &str, key: &str, query: &str, headers: &[(&str, &str)], body: &[u8], sent: &mut dyn FnMut(usize) -> bool) -> Result<Answer, Problem> {
        let sum = hex(&sha256(body).map_err(Problem::Said)?);
        let (host, path) = (self.place.host_line(), self.place.path(key));
        let request = Request { verb, host: &host, path: &path, query, headers, body: &sum };
        let headers = self.signer().headers(&request).map_err(Problem::Said)?;
        let line = match self.line.take() {
            Some(line) => line,
            None => Line::to(&self.place.server(), self.place.port, self.place.secure, self.place.is_near())?,
        };
        let path = if query.is_empty() { path } else { format!("{path}?{query}") };
        let asked = line.ask(&Ask { verb, path: &path, headers: &headers, body }, sent);
        // Without the address, which says whose storage it is.
        let answer = asked.inspect_err(|why| crate::log::info("cloud", &format!("{verb}: no answer: {why}")))?;
        if !answer.is_fine() {
            let code = tag(&String::from_utf8_lossy(&answer.body), "Code").unwrap_or_default();
            let code: String = code.chars().filter(char::is_ascii_alphanumeric).take(40).collect();
            crate::log::info("cloud", &format!("{verb}: the storage answered {} {code}", answer.status));
        }
        // After an error the next one starts anew.
        self.line = Some(line);
        Ok(answer)
    }
}

/// What the storage says about the size of a file.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Size {
    Known(u64),
    Nothing,
    /// The key may save files, but not ask for them.
    Secret,
}

/// What is between `<name>` and `</name>`.
pub(super) fn tag(xml: &str, name: &str) -> Option<String> {
    let (_, rest) = xml.split_once(&format!("<{name}>"))?;
    let (inside, _) = rest.split_once(&format!("</{name}>"))?;
    let signs = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#34;", "\""), ("&#39;", "'"), ("&apos;", "'"), ("&amp;", "&")];
    Some(signs.iter().fold(inside.to_owned(), |text, (code, sign)| text.replace(code, sign)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(status: u32, body: &str) -> Problem {
        Problem::in_answer(&Answer { status, body: body.as_bytes().to_vec(), ..Default::default() })
    }

    fn error(code: &str) -> String {
        format!("<?xml version=\"1.0\"?><Error><Code>{code}</Code><Message>It &amp; that &lt;x&gt;</Message></Error>")
    }

    #[test]
    fn what_the_storage_says() {
        for (status, code, problem) in [
            (403, "SignatureDoesNotMatch", Problem::WrongSecret),
            (403, "InvalidAccessKeyId", Problem::WrongKey),
            (401, "Unauthorized", Problem::WrongKey),
            (403, "RequestTimeTooSkewed", Problem::WrongClock),
            (403, "AccessDenied", Problem::NotAllowed),
            (404, "NoSuchBucket", Problem::NoBucket),
            (503, "SlowDown", Problem::Busy),
            (500, "InternalError", Problem::Busy),
            (200, "InternalError", Problem::Busy),
            (400, "RequestTimeout", Problem::Busy),
            (507, "XMinioStorageFull", Problem::Full),
            (400, "InvalidArgument", Problem::Said("It & that <x>".into())),
        ] {
            assert_eq!(said(status, &error(code)), problem, "{code}");
        }
        assert_eq!(said(405, "<html>Nothing here</html>"), Problem::NotStorage);
        assert_eq!(said(502, "<html>Bad gateway</html>"), Problem::Busy);
        assert_eq!(said(400, "<Error><Code>Odd</Code></Error>"), Problem::Said("Odd".into()));
    }

    #[test]
    fn the_log_has_nothing_the_storage_said() {
        assert_eq!(said(404, &error("NoSuchBucket")).for_log(), "NoBucket");
        let named = "<Error><Code>Odd</Code><Message>Marlo's bucket is asleep</Message></Error>";
        assert!(!said(400, named).for_log().contains("Marlo"));
    }

    #[test]
    fn only_what_passes_is_tried_again() {
        assert!(Problem::from(Fail::Windows(12029)).passes() && Problem::Busy.passes());
        assert!(!Problem::from(Fail::Windows(12175)).passes() && !Problem::from(Fail::Stopped).passes() && !Problem::WrongKey.passes());
    }

    #[test]
    fn what_is_between_tags() {
        assert_eq!(tag("<a><UploadId>x&quot;1&amp;lt;</UploadId></a>", "UploadId").as_deref(), Some("x\"1&lt;"));
        assert_eq!(tag("<UploadId>x", "UploadId"), None);
    }
}
