{
  description = "Troy Disk Auditor - fast native Rust disk space analyzer with an interactive sunburst map";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };
      lib = pkgs.lib;

      runtimeLibs = with pkgs; [
        dbus
        libGL
        libxkbcommon
        wayland
        xorg.libX11
        xorg.libXcursor
        xorg.libXi
        xorg.libXrandr
        xorg.libxcb
      ];

      troy-disk-auditor = pkgs.rustPlatform.buildRustPackage {
        pname = "troy-disk-auditor";
        version = "0.12.0";

        src = lib.cleanSource ./.;

        cargoLock = {
          lockFile = ./Cargo.lock;
        };

        cargoBuildFlags = [ "-p" "troy-app" "--bin" "troy-disk-auditor" ];
        doCheck = false;

        nativeBuildInputs = with pkgs; [
          makeWrapper
          pkg-config
        ];

        buildInputs = runtimeLibs;

        postInstall = ''
          install -Dm0644 packaging/linux/troy-disk-auditor.desktop \
            "$out/share/applications/troy-disk-auditor.desktop"
          install -Dm0644 packaging/linux/io.github.qzartec.TroyDiskAuditor.metainfo.xml \
            "$out/share/metainfo/io.github.qzartec.TroyDiskAuditor.metainfo.xml"
          install -Dm0644 packaging/linux/troy-disk-auditor-256.png \
            "$out/share/icons/hicolor/256x256/apps/troy-disk-auditor.png"
          install -Dm0644 LICENSE "$out/share/licenses/troy-disk-auditor/LICENSE"
          install -Dm0644 NOTICE "$out/share/licenses/troy-disk-auditor/NOTICE"
          install -Dm0644 THIRD-PARTY-NOTICES.txt "$out/share/licenses/troy-disk-auditor/THIRD-PARTY-NOTICES.txt"
        '';

        postFixup = ''
          wrapProgram "$out/bin/troy-disk-auditor" \
            --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath runtimeLibs}"
        '';

        meta = with lib; {
          description = "Fast native Rust disk space analyzer with an interactive sunburst map";
          homepage = "https://github.com/qzartec/troy-disk-auditor";
          license = licenses.asl20;
          mainProgram = "troy-disk-auditor";
          platforms = [ "x86_64-linux" ];
        };
      };
    in
    {
      packages.${system} = {
        inherit troy-disk-auditor;
        default = troy-disk-auditor;
      };

      apps.${system} = {
        troy-disk-auditor = {
          type = "app";
          program = "${troy-disk-auditor}/bin/troy-disk-auditor";
        };
        default = self.apps.${system}.troy-disk-auditor;
      };

      devShells.${system}.default = pkgs.mkShell {
        inputsFrom = [ troy-disk-auditor ];
        LD_LIBRARY_PATH = lib.makeLibraryPath runtimeLibs;
      };
    };
}
