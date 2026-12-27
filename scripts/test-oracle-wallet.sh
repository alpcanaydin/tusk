#!/bin/bash
# Run the Oracle wallet test against a local server on 127.0.0.1:31521
# (gvenzl/oracle-free, user and password "ramen"): makes a throwaway CA and a
# wallet zip, and a TLS proxy on :31522 that demands the wallet's certificate.
set -euo pipefail
cd "$(dirname "$0")/.."
t="$(mktemp -d)"
trap 'kill "${proxy:-}" 2>/dev/null || true; rm -rf "$t"' EXIT
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=test-ca \
  -addext basicConstraints=critical,CA:TRUE -keyout "$t/ca.key" -out "$t/ca.pem" 2>/dev/null
for n in server client; do
  openssl req -newkey rsa:2048 -nodes -subj "/CN=$n" -keyout "$t/$n.key" -out "$t/$n.csr" 2>/dev/null
  printf 'subjectAltName=DNS:localhost\nbasicConstraints=CA:FALSE\n' > "$t/ext"
  openssl x509 -req -in "$t/$n.csr" -CA "$t/ca.pem" -CAkey "$t/ca.key" -CAcreateserial \
    -days 2 -extfile "$t/ext" -out "$t/$n.pem" 2>/dev/null
done
mkdir "$t/w"
# The CA first and the key last: the driver must not depend on the order.
{ cat "$t/ca.pem" "$t/client.pem"
  openssl pkcs8 -topk8 -v2 aes-256-cbc -passout pass:Wallet_1 -in "$t/client.key"
} > "$t/w/ewallet.pem"
echo 'mydb_high = (description=(address=(protocol=tcps)(port=31522)(host=localhost))(connect_data=(service_name=FREEPDB1)))' > "$t/w/tnsnames.ora"
(cd "$t/w" && zip -q ../wallet.zip ewallet.pem tnsnames.ora)
cat > "$t/proxy.py" <<'PY'
import socket, ssl, sys, threading
d = sys.argv[1]
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain(d + "/server.pem", d + "/server.key")
ctx.load_verify_locations(d + "/ca.pem")
ctx.verify_mode = ssl.CERT_REQUIRED
def serve(raw):
    try:
        a = ctx.wrap_socket(raw, server_side=True)
    except (ssl.SSLError, OSError):
        return
    b = socket.create_connection(("127.0.0.1", 31521))
    def pump(x, y):
        try:
            while data := x.recv(65536):
                y.sendall(data)
        except OSError:
            pass
        for s in (x, y):
            try: s.shutdown(socket.SHUT_RDWR)
            except OSError: pass
    threading.Thread(target=pump, args=(a, b), daemon=True).start()
    pump(b, a)
l = socket.create_server(("127.0.0.1", 31522))
while True:
    threading.Thread(target=serve, args=(l.accept()[0],), daemon=True).start()
PY
python3 "$t/proxy.py" "$t" & proxy=$!
sleep 1
ORACLE_TEST_WALLET="$t/wallet.zip" RAMEN_DATA_DIR="$t/data" cargo test live_wallet
