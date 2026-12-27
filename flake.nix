{
  description = "Ramen database client for Nix and NixOS";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";

  outputs =
    { nixpkgs, ... }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      ramen = pkgs.callPackage ./nix/package.nix { };
    in
    {
      packages.${system} = {
        inherit ramen;
        default = ramen;
        # Configurations written before 0.3.0 use the app's old name.
        tusk = ramen;
      };

      apps.${system}.default = {
        type = "app";
        program = "${ramen}/bin/ramen";
        meta.description = ramen.meta.description;
      };

      overlays.default = final: _prev: {
        ramen = final.callPackage ./nix/package.nix { };
        # The overlay's name before 0.3.0, when the app was called Tusk.
        tusk-database = final.ramen;
      };

      checks.${system} = {
        package = ramen;
        runtime = pkgs.callPackage ./nix/check.nix { inherit ramen; };
        formatting = pkgs.runCommand "ramen-nix-formatting" { nativeBuildInputs = [ pkgs.nixfmt ]; } ''
          nixfmt --check ${./flake.nix} ${./nix/package.nix} ${./nix/check.nix}
          touch "$out"
        '';
      };

      formatter.${system} = pkgs.nixfmt-tree;
    };
}
