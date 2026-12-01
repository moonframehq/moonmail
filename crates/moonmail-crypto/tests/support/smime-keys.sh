# Called in a fresh private directory by smime_exchange.rs.
set -eu
umask 077
# Some OpenSSL configurations already set basicConstraints for req -x509.
# Supply the whole test profile so the CA receives each extension exactly once.
cat > ca.cnf <<'CONF'
[req]
distinguished_name = dn
x509_extensions = ca
[dn]
[ca]
basicConstraints = critical,CA:TRUE
keyUsage = critical,keyCertSign,cRLSign
subjectKeyIdentifier = hash
CONF
openssl req -config ca.cnf -x509 -newkey rsa:2048 -nodes -sha256 -days 1 \
    -subj '/CN=Moonmail ephemeral CA' -keyout ca.key -out ca.pem
for name in alice bob; do
    openssl req -newkey rsa:2048 -nodes -sha256 -subj "/CN=$name/emailAddress=$name@example.test" \
        -keyout "$name.key" -out "$name.csr"
    cat > leaf.ext <<EXT
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=emailProtection
subjectAltName=email:$name@example.test
EXT
    openssl x509 -req -in "$name.csr" -CA ca.pem -CAkey ca.key -CAcreateserial \
        -days 1 -sha256 -extfile leaf.ext -out "$name.pem"
    openssl x509 -in "$name.pem" -outform DER -out "$name.der"
    openssl pkcs12 -export -in "$name.pem" -inkey "$name.key" -passout pass:test-only \
        -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 -out "$name.p12"
done
openssl x509 -in ca.pem -outform DER -out ca.der
