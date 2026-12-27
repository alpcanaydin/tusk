{
  lib,
  stdenvNoCC,
  stdenv,
  fetchurl,
  autoPatchelfHook,
  dpkg,
  makeBinaryWrapper,
  dbus,
  fontconfig,
  libxcb,
  libxkbcommon,
  vulkan-loader,
  wayland,
  postgresql_18,
}:

let
  runtimeLibraries = [
    dbus
    fontconfig
    libxkbcommon
    vulkan-loader
    wayland
  ];
in
stdenvNoCC.mkDerivation (finalAttrs: {
  pname = "ramen";
  # Pin a published release: Cargo.toml may already name an unreleased version.
  version = "0.3.0";

  src = fetchurl {
    url = "https://github.com/reyzai/ramen/releases/download/v${finalAttrs.version}/Ramen-${finalAttrs.version}-ubuntu-amd64.deb";
    hash = "sha256-EjeVTrZudG9WvCeTfC8yC//86j98/3H48puwul7o24M=";
  };

  nativeBuildInputs = [
    autoPatchelfHook
    dpkg
    makeBinaryWrapper
  ];
  buildInputs = runtimeLibraries ++ [
    stdenv.cc.cc.lib
    libxcb
  ];
  runtimeDependencies = map lib.getLib runtimeLibraries;
  strictDeps = true;

  unpackPhase = ''
    runHook preUnpack
    dpkg-deb -x "$src" source
    runHook postUnpack
  '';

  installPhase = ''
    runHook preInstall
    mkdir -p "$out"
    cp -a source/usr/. "$out/"

    # Keep the bundled, patched language servers private to Ramen.
    mkdir -p "$out/libexec/ramen"
    mv "$out/bin/postgres-language-server" "$out/bin/sqls" "$out/libexec/ramen/"
    substituteInPlace "$out/share/applications/ramen.desktop" \
      --replace-fail "Exec=ramen" "Exec=$out/bin/ramen"
    runHook postInstall
  '';

  postFixup = ''
    wrapProgram "$out/bin/ramen" \
      --prefix LD_LIBRARY_PATH : "/run/opengl-driver/lib:${lib.makeLibraryPath runtimeLibraries}" \
      --prefix PATH : "${lib.makeBinPath [ postgresql_18 ]}" \
      --set-default RAMEN_PG_BIN "${lib.getBin postgresql_18}/bin" \
      --set-default RAMEN_PGLS "$out/libexec/ramen/postgres-language-server" \
      --set-default RAMEN_SQLS "$out/libexec/ramen/sqls"
  '';

  meta = {
    description = "Native GPU-rendered database client with bundled SQL language servers";
    homepage = "https://github.com/reyzai/ramen";
    license = lib.licenses.mit;
    platforms = [ "x86_64-linux" ];
    sourceProvenance = [ lib.sourceTypes.binaryNativeCode ];
    mainProgram = "ramen";
  };
})
