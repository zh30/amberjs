# Homebrew formula template for Amberjs. Darwin URLs match release-assets.yml
# archives (`amber-v#{version}-*-apple-darwin.tar.gz`). macOS SHA256 lines stay
# all-zero until a tag release builds both Darwin tarballs on the self-hosted
# `amber-macos` runner and this file is rewritten by update_homebrew_formula.py.
# Linux hashes track the last published release. zh30/homebrew-tap does not
# carry this formula yet; do not document `brew install` until that tap exists.
class Amber < Formula
  desc "JavaScript/TypeScript runtime built with Rust and V8"
  homepage "https://amberjs.com"
  version "1.18.1"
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
      sha256 "766eba1f8e6bd79172b3816d0fab5a65dcf1c78ff344d787ad2a37a60434064f"
    else
      url "https://github.com/zh30/amberjs/releases/download/v#{version}/amber-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "1cca29d6a20d7b7dee2eb6aa266984d2782529d8b45f8fcf9c658ad8fc1ce369"
    end
  end

  def install
    bin.install "amber"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/amber --version")
  end
end
