//! Signs what the storage is asked: Amazon's "Signature Version 4", which the
//! others have taken over. The secret key itself is never sent.

use crate::win32::{hex, hmac_sha256, utc_datetime_parts};

const WAY: &str = "AWS4-HMAC-SHA256";

/// Who asks, and when.
pub struct Signer<'a> {
    pub key_id: &'a str,
    pub secret: &'a str,
    pub region: &'a str,
    pub now: i64,
}

/// What is asked. Path and query are encoded already, the query in the order
/// of the alphabet.
pub struct Request<'a> {
    pub verb: &'a str,
    pub host: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    /// Others to sign, their names in small letters.
    pub headers: &'a [(&'a str, &'a str)],
    /// The checksum of what is sent.
    pub body: &'a str,
}

impl Signer<'_> {
    /// All header lines but `Host`, which is sent anyway.
    pub fn headers(&self, what: &Request) -> Result<String, String> {
        let now = stamp(self.now);
        let mut all = vec![("host", what.host), ("x-amz-content-sha256", what.body), ("x-amz-date", now.as_str())];
        all.extend(what.headers);
        all.sort_unstable();
        let names: Vec<&str> = all.iter().map(|(name, _)| *name).collect();
        let signature = self.signature(&now, what, &all)?;
        let mut lines: String = all.iter().filter(|(name, _)| *name != "host").map(|(name, value)| format!("{name}: {value}\r\n")).collect();
        lines += &format!("Authorization: {WAY} Credential={}/{}, SignedHeaders={}, Signature={signature}", self.key_id, self.scope(&now), names.join(";"));
        Ok(lines)
    }

    /// The query of a link that everybody can open for so many seconds.
    pub fn link(&self, host: &str, path: &str, secs: u32) -> Result<String, String> {
        let now = stamp(self.now);
        let who = encode(&format!("{}/{}", self.key_id, self.scope(&now)), false);
        let query = format!("X-Amz-Algorithm={WAY}&X-Amz-Credential={who}&X-Amz-Date={now}&X-Amz-Expires={secs}&X-Amz-SignedHeaders=host");
        let what = Request { verb: "GET", host, path, query: &query, headers: &[], body: "UNSIGNED-PAYLOAD" };
        let signature = self.signature(&now, &what, &[("host", host)])?;
        Ok(format!("{query}&X-Amz-Signature={signature}"))
    }

    fn scope(&self, now: &str) -> String {
        format!("{}/{}/s3/aws4_request", &now[..8], self.region)
    }

    fn signature(&self, now: &str, what: &Request, headers: &[(&str, &str)]) -> Result<String, String> {
        let lines: String = headers.iter().map(|(name, value)| format!("{name}:{}\n", value.trim())).collect();
        let names: Vec<&str> = headers.iter().map(|(name, _)| *name).collect();
        let Request { verb, path, query, body, .. } = what;
        let whole = format!("{verb}\n{path}\n{query}\n{lines}\n{}\n{body}", names.join(";"));
        let text = format!("{WAY}\n{now}\n{}\n{}", self.scope(now), hex(&crate::win32::sha256(whole.as_bytes())?));
        let mut key = hmac_sha256(format!("AWS4{}", self.secret).as_bytes(), &now.as_bytes()[..8])?;
        for part in [self.region, "s3", "aws4_request"] {
            key = hmac_sha256(&key, part.as_bytes())?;
        }
        Ok(hex(&hmac_sha256(&key, text.as_bytes())?))
    }
}

/// A moment like `20130524T000000Z`.
fn stamp(unix: i64) -> String {
    let (year, month, day, hour, minute, second) = utc_datetime_parts(unix).unwrap_or((1970, 1, 1, 0, 0, 0));
    format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z")
}

/// Everything but plain letters, digits and `-._~` as `%` and two digits.
pub(super) fn encode(text: &str, keep_slashes: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(byte.into()),
            b'/' if keep_slashes => out.push('/'),
            _ => out += &format!("%{byte:02X}"),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // The examples in Amazon's description of Signature Version 4.
    const EXAMPLE: Signer = Signer {
        key_id: "AKIAIOSFODNN7EXAMPLE",
        secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        region: "us-east-1",
        // 24 May 2013, midnight.
        now: 1_369_353_600,
    };
    const HOST: &str = "examplebucket.s3.amazonaws.com";
    const NOTHING: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    fn signature(what: &Request) -> (String, String) {
        let lines = EXAMPLE.headers(what).unwrap();
        let (_, names) = lines.split_once("SignedHeaders=").unwrap();
        let (names, signature) = names.split_once(", Signature=").unwrap();
        (names.to_owned(), signature.to_owned())
    }

    #[test]
    fn asking_for_a_file() {
        let what = Request { verb: "GET", host: HOST, path: "/test.txt", query: "", headers: &[("range", "bytes=0-9")], body: NOTHING };
        let lines = EXAMPLE.headers(&what).unwrap();
        assert_eq!(
            lines,
            "range: bytes=0-9\r\n\
             x-amz-content-sha256: e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\r\n\
             x-amz-date: 20130524T000000Z\r\n\
             Authorization: AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, \
             SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, \
             Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    #[test]
    fn sending_a_file() {
        let body = hex(&crate::win32::sha256(b"Welcome to Amazon S3.").unwrap());
        let headers = [("x-amz-storage-class", "REDUCED_REDUNDANCY"), ("date", "Fri, 24 May 2013 00:00:00 GMT")];
        let path = format!("/{}", encode("test$file.text", true));
        let (names, signature) = signature(&Request { verb: "PUT", host: HOST, path: &path, query: "", headers: &headers, body: &body });
        assert_eq!(names, "date;host;x-amz-content-sha256;x-amz-date;x-amz-storage-class");
        assert_eq!(signature, "98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd");
    }

    #[test]
    fn asking_with_a_query() {
        for (query, wanted) in [
            ("lifecycle=", "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543"),
            ("max-keys=2&prefix=J", "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7"),
        ] {
            let what = Request { verb: "GET", host: HOST, path: "/", query, headers: &[], body: NOTHING };
            assert_eq!(signature(&what).1, wanted, "{query}");
        }
    }

    #[test]
    fn a_link_for_everybody() {
        assert_eq!(
            EXAMPLE.link(HOST, "/test.txt", 86_400).unwrap(),
            "X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKIAIOSFODNN7EXAMPLE%2F20130524%2Fus-east-1%2Fs3%2Faws4_request\
             &X-Amz-Date=20130524T000000Z&X-Amz-Expires=86400&X-Amz-SignedHeaders=host\
             &X-Amz-Signature=aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"
        );
    }

    #[test]
    fn names_with_signs_in_them() {
        assert_eq!(encode("CS 2/ä+(1).mp4", true), "CS%202/%C3%A4%2B%281%29.mp4");
        assert_eq!(encode("a/b~c_d-e", false), "a%2Fb~c_d-e");
    }
}
