{
  runCommand,
  writeText,
  desktop-file-utils,
  glibc,
  jq,
  postgresql_18,
  ramen,
}:

let
  initialize = writeText "ramen-mcp-initialize.json" ''
    {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}
  '';
in
runCommand "ramen-nix-runtime-check"
  {
    nativeBuildInputs = [
      desktop-file-utils
      jq
    ];
  }
  ''
    # Exercise the real Ramen executable without a display or a database.
    env -u DISPLAY -u WAYLAND_DISPLAY \
      ${ramen}/bin/ramen --mcp-bridge "$TMPDIR/unused.sock" < ${initialize} \
      | jq -e '.result.serverInfo.name == "ramen" and .result.serverInfo.version == "${ramen.version}"'

    for binary in ${ramen}/bin/.ramen-wrapped ${ramen}/libexec/ramen/*; do
      ${glibc.bin}/bin/ldd "$binary" > dependencies.txt
      if grep -q 'not found' dependencies.txt; then
        cat dependencies.txt
        exit 1
      fi
    done

    ${ramen}/libexec/ramen/postgres-language-server --version
    ${ramen}/libexec/ramen/sqls -version
    for tool in pg_dump pg_restore psql; do
      ${postgresql_18}/bin/"$tool" --version
    done

    desktop-file-validate ${ramen}/share/applications/ramen.desktop
    test -s ${ramen}/share/icons/hicolor/1024x1024/apps/ramen.png
    test -s ${ramen}/share/icons/hicolor/scalable/apps/ramen.svg
    touch "$out"
  ''
