#!/usr/bin/env bash
# Regenerates the static TLS fixtures used by tests/conformance/fixtures/tls_*.js, https_*.js,
# http2_tls_*.js and tests/tls_*_tests.rs. Output is committed; run only when certs must be rotated.
set -euo pipefail
cd "$(dirname "$0")"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

mkca() { # name cn
  openssl req -x509 -newkey rsa:2048 -nodes -keyout "$1.key" -out "$1.pem" -days 36500 \
    -subj "/CN=$2" -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" 2>/dev/null
}

mkleaf() { # name ca cn san eku startdate enddate
  local name=$1 ca=$2 cn=$3 san=$4 eku=$5 start=$6 end=$7
  openssl req -newkey rsa:2048 -nodes -keyout "$name.key" -out "$WORK/$name.csr" -subj "/CN=$cn" 2>/dev/null
  cat >"$WORK/$name.ext" <<EXT
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=$eku
subjectAltName=$san
EXT
  mkdir -p "$WORK/db"
  : >"$WORK/db/index.txt"
  echo 1000 >"$WORK/db/serial"
  cat >"$WORK/ca.cnf" <<CNF
[ca]
default_ca=CA_default
[CA_default]
dir=$WORK/db
database=\$dir/index.txt
new_certs_dir=\$dir
serial=\$dir/serial
default_md=sha256
policy=policy_any
unique_subject=no
copy_extensions=none
[policy_any]
commonName=supplied
CNF
  openssl ca -batch -config "$WORK/ca.cnf" -cert "$ca.pem" -keyfile "$ca.key" -in "$WORK/$name.csr" \
    -out "$name.pem" -notext -extfile "$WORK/$name.ext" -startdate "$start" -enddate "$end" 2>/dev/null
}

FAR=21251231235959Z
mkca ca "Amber Test CA"
mkca rogue-ca "Amber Rogue CA"
mkleaf server ca localhost "DNS:localhost,IP:127.0.0.1" serverAuth 20200101000000Z "$FAR"
mkleaf other ca other.example "DNS:other.example" serverAuth 20200101000000Z "$FAR"
mkleaf expired ca localhost "DNS:localhost,IP:127.0.0.1" serverAuth 20190101000000Z 20200101000000Z
mkleaf client ca amber-client "DNS:amber-client" clientAuth 20200101000000Z "$FAR"
mkleaf rogue-client rogue-ca amber-rogue-client "DNS:amber-rogue-client" clientAuth 20200101000000Z "$FAR"
openssl req -x509 -newkey rsa:2048 -nodes -keyout selfsigned.key -out selfsigned.pem -days 36500 \
  -subj "/CN=localhost" -addext "subjectAltName=DNS:localhost,IP:127.0.0.1" \
  -addext "basicConstraints=critical,CA:FALSE" 2>/dev/null
cat server.pem ca.pem >server-chain.pem
