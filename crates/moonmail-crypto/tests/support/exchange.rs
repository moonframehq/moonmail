pub const ALICE: &str = "alice@example.test";
pub const BOB: &str = "bob@example.test";
pub const ENTITY: &[u8] = b"Content-Type: multipart/mixed; boundary=example\r\n\r\n--example\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nCaf=C3=A9 for Bob.\r\n--example\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=bytes.bin\r\nContent-Transfer-Encoding: base64\r\n\r\nAP8BAgM=\r\n--example--\r\n";

pub fn message() -> Vec<u8> {
    [b"From: alice@example.test\r\nTo: bob@example.test\r\nSubject: exchange\r\nMIME-Version: 1.0\r\n".as_slice(), ENTITY].concat()
}
