# Local changes to oracle-rs 0.1.7

This is oracle-rs 0.1.7 from crates.io (MIT OR Apache-2.0) with:

1. [stiang/oracle-rs#25](https://github.com/stiang/oracle-rs/pull/25), which
   includes [#10](https://github.com/stiang/oracle-rs/pull/10): servers older
   than 21c (18c, 19c) no longer fail with a buffer underflow, results larger
   than one packet are read whole, and 23ai pagination works.
2. Listener redirects (RAC / SCAN): `Connection::send_connect_packet` follows
   a REDIRECT to the node's own listener.
3. Wallets (`transport/tls.rs`): the client certificate and the encrypted key
   are found wherever they are in `ewallet.pem`, and a wrong wallet password is
   an error instead of a connection without a client certificate. Keys that
   older tools encrypted (3DES, HMAC-SHA1) open too.
4. TLS works in a program with several rustls crypto providers (it panicked).

Drop this copy once a published release has them all.
