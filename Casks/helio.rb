# Written by tools/update-casks for each release: change that script, not
# this file.
cask "helio" do
  arch arm: "arm64", intel: "x86_64"

  version "0.11.0"
  sha256 arm:   "0c1b884ab6d7b8666490388163e3e71824d1862e4be20312b8cd25dde8754281",
         intel: "547c2283395f191447adfa0577e8cced43a86dc4be295682589e3e9c55be1af3"

  url "https://github.com/mihaicristianfarcas/helio/releases/download/v#{version}/Helio-#{version}-macos-#{arch}.zip"
  name "Helio"
  desc "Desktop and game streaming, client and host, post-quantum encrypted"
  homepage "https://github.com/mihaicristianfarcas/helio"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on macos: :tahoe

  app "Helio.app"

  uninstall quit: "dev.mihaicristian.helio"

  zap launchctl: "dev.mihaicristian.helio.host",
      delete:    "/etc/paths.d/helio",
      trash:     [
        "~/Library/Application Support/Helio Host",
        "~/Library/Application Support/Helio",
        "~/Library/LaunchAgents/dev.mihaicristian.helio.host.plist",
        "~/Library/LaunchAgents/dev.mihaicristian.helio.plist",
        "~/Library/Logs/Helio",
        "~/Library/Preferences/dev.mihaicristian.helio.plist",
      ]

  caveats <<~EOS
    Hosting is off until you turn it on in Helio (Settings > Hosting). macOS
    then asks for Screen Recording and Accessibility for Helio Host
    inside Helio.
  EOS
end
