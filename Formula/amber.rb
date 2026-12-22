# Homebrew formula template for Amberjs. Not installable yet: the SHA256 values
# below are placeholders and zh30/homebrew-tap does not carry this formula.
# Do not document a `brew install` command until both are fixed.
class Amber < Formula
  desc "JavaScript/TypeScript runtime built with Rust and V8"
  homepage "https://amberjs.com"
  version "1.18.0"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/zh30/amberjs/releases/download/v#{version}/amber-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "0000000000000000000000000000000000000000000000000000000000000000"
    else
      url "https://github.com/zh30/amberjs/releases/download/v#{version}/amber-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "0000000000000000000000000000000000000000000000000000000000000000"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/zh30/amberjs/releases/download/v#{version}/amber-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "0000000000000000000000000000000000000000000000000000000000000000"
    else
      url "https://github.com/zh30/amberjs/releases/download/v#{version}/amber-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "0000000000000000000000000000000000000000000000000000000000000000"
    end
  end

  def install
    bin.install "amber"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/amber --version")
  end
end
