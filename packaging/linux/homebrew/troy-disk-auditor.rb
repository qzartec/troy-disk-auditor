class TroyDiskAuditor < Formula
  desc "Fast native Rust disk space analyzer with an interactive sunburst map"
  homepage "https://github.com/qzartec/troy-disk-auditor"
  version "0.8.0"
  license "Apache-2.0"

  on_linux do
    on_intel do
      url "https://github.com/qzartec/troy-disk-auditor/releases/download/v0.8.0-1.fc45/Troy-Disk-Auditor-0.8.0-x86_64.AppImage",
          using: :nounzip
      sha256 "396913b96eacaa489d3dac3e38f7ebf3df3a066017826ddccc1fb760f5bfb942"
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
