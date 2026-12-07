#!/usr/bin/env bash
# Regenerate the synthetic S/MIME vectors in fixtures/crypto. Every key and
# certificate here is a throwaway test credential made by this script; none
# protects real mail. OpenPGP tests make their keys at run time with gpg.
set -euo pipefail
out=${1:-fixtures/crypto}
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

openssl req -x509 -newkey rsa:2048 -nodes -days 7300 -sha256 \
    -subj "/CN=Moonmail Test CA/O=Moonmail Synthetic" \
    -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" \
    -keyout "$work/ca.key" -out "$out/ca.pem"

cat > "$work/leaf.ext" <<'EOF'
basicConstraints=CA:FALSE
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=emailProtection
subjectAltName=email:alice@example.test
EOF
openssl req -newkey rsa:2048 -nodes -sha256 \
    -subj "/CN=Alice Example/emailAddress=alice@example.test" \
    -keyout "$work/alice.key" -out "$work/alice.csr"
openssl x509 -req -in "$work/alice.csr" -CA "$out/ca.pem" -CAkey "$work/ca.key" \
    -set_serial 2 -days 7000 -sha256 -extfile "$work/leaf.ext" -out "$out/alice.pem"
# Apple's importer still expects the classic PKCS#12 algorithms.
openssl pkcs12 -export -inkey "$work/alice.key" -in "$out/alice.pem" -certfile "$out/ca.pem" \
    -name "Alice Example" -passout pass:moonmail-test \
    -certpbe PBE-SHA1-3DES -keypbe PBE-SHA1-3DES -macalg sha1 -out "$out/alice.p12"

content="$work/content.txt"
printf 'Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 7bit\r\n\r\nSynthetic signed body.\r\nSecond line.\r\n' > "$content"
headers() {
    printf 'From: %s\r\nTo: bob@example.test\r\nSubject: %s\r\nDate: Sat, 28 Nov 2026 10:00:00 +0000\r\nMessage-ID: <%s@example.test>\r\n' "$1" "$2" "$3"
}
openssl cms -sign -in "$content" -binary -signer "$out/alice.pem" -inkey "$work/alice.key" \
    -md sha256 -outform DER -out "$work/detached.p7s"
signature=$(base64 < "$work/detached.p7s" | fold -w 76 | sed 's/$/\r/')
signed() {
    headers "$1" "$2" "$3"
    printf 'MIME-Version: 1.0\r\nContent-Type: multipart/signed; protocol="application/pkcs7-signature"; micalg=sha-256; boundary="sig-b"\r\n\r\n'
    printf 'This is a signed message.\r\n--sig-b\r\n'
    cat "$4"
    printf '\r\n--sig-b\r\nContent-Type: application/pkcs7-signature; name="smime.p7s"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename="smime.p7s"\r\n\r\n'
    printf '%s\r\n' "$signature"
    printf '\r\n--sig-b--\r\n'
}
signed "Alice Example <alice@example.test>" "Signed" "signed" "$content" > "$out/smime-signed.eml"
signed "Mallory <mallory@example.test>" "Signed by someone else" "mismatch" "$content" > "$out/smime-mismatch.eml"
sed 's/Synthetic signed body\./Synthetic altered body./' "$content" > "$work/altered.txt"
signed "Alice Example <alice@example.test>" "Tampered" "tampered" "$work/altered.txt" > "$out/smime-tampered.eml"

openssl cms -sign -in "$content" -binary -nodetach -signer "$out/alice.pem" -inkey "$work/alice.key" \
    -md sha256 -outform DER -out "$work/opaque.p7m"
{
    headers "Alice Example <alice@example.test>" "Opaque signed" "opaque"
    printf 'MIME-Version: 1.0\r\nContent-Type: application/pkcs7-mime; smime-type=signed-data; name="smime.p7m"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename="smime.p7m"\r\n\r\n'
    base64 < "$work/opaque.p7m" | fold -w 76 | sed 's/$/\r/'
} > "$out/smime-opaque.eml"

openssl cms -encrypt -in "$content" -binary -aes256 -outform DER -out "$work/enveloped.p7m" "$out/alice.pem"
{
    headers "Bob <bob@example.test>" "Encrypted" "encrypted"
    printf 'MIME-Version: 1.0\r\nContent-Type: application/pkcs7-mime; smime-type=enveloped-data; name="smime.p7m"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename="smime.p7m"\r\n\r\n'
    base64 < "$work/enveloped.p7m" | fold -w 76 | sed 's/$/\r/'
} > "$out/smime-encrypted.eml"
echo "Wrote synthetic S/MIME vectors to $out"
