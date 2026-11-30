# Called in a fresh private directory by smime_exchange.rs.
set -eu
umask 077
openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days 1 \
    -subj '/CN=Moonmail ephemeral CA' -addext 'basicConstraints=critical,CA:TRUE' \
    -addext 'keyUsage=critical,keyCertSign,cRLSign' -keyout ca.key -out ca.pem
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
