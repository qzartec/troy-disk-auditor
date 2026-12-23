class TroyDiskAuditor < Formula
  desc "Fast native Rust disk space analyzer with an interactive sunburst map"
  homepage "https://github.com/qzartec/troy-disk-auditor"
  version "0.6.0"
  license "Apache-2.0"

  on_linux do
    on_intel do
      url "https://github.com/qzartec/troy-disk-auditor/releases/download/v0.6.0-1.fc45/Troy-Disk-Auditor-0.6.0-x86_64.AppImage",
          using: :nounzip
      sha256 "a6e025514456e36332ece460a04519c1b78203b34116d1a812fe0f512894fada"
    end
  end

  def install
    bin.install "Troy-Disk-Auditor-#{version}-x86_64.AppImage" => "troy-disk-auditor"
    chmod 0755, bin/"troy-disk-auditor"
  end

  test do
    assert_path_exists bin/"troy-disk-auditor"
    assert_predicate bin/"troy-disk-auditor", :executable?
  end
end
