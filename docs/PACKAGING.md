# macOS Packaging

Mox ships as a native `.app` bundle inside a DMG. No Electron, no embedded
WebView.

## Build the app and DMG

```sh
scripts/package-macos.sh           # -> target/macos/Mox-<version>.dmg
```

The script builds `mox-app` in release mode, assembles `Mox.app`, signs it,
and creates a compressed DMG containing `Mox.app` and an `Applications`
symlink. It prints the DMG's SHA-256.

## Bundle contents

```
Mox.app/Contents/
  Info.plist          bundle id dev.mox.app, version from the workspace Cargo.toml
  MacOS/mox           native executable
  Resources/AppIcon.icns
```

`Info.plist` declares the microphone and screen-recording usage strings so
macOS can prompt with a Mox-branded explanation.

## Signing

Credentials are never hardcoded. To sign with a Developer ID:

```sh
export MOX_CODESIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)"
scripts/package-macos.sh
```

Without it the bundle gets an ad-hoc signature, which is enough for local
runs and permission prompts but **cannot be notarized**.

## Notarization (not run automatically)

1. Sign with a Developer ID (above).
2. Store credentials in the keychain once:

   ```sh
   xcrun notarytool store-credentials mox-notary \
       --apple-id "$APPLE_ID" --team-id "$TEAM_ID" \
       --password "$APP_SPECIFIC_PASSWORD"
   ```

3. Submit and wait:

   ```sh
   xcrun notarytool submit target/macos/Mox-0.1.0.dmg \
       --keychain-profile mox-notary --wait
   ```

4. Staple the ticket so the DMG validates offline:

   ```sh
   xcrun stapler staple target/macos/Mox-0.1.0.dmg
   ```

Nothing is submitted to Apple automatically, and no release is published
without authorization.

## Data locations

- Settings and history: `~/Library/Application Support/mox/`
- Models: the model root under the same data directory (`stt/`,
  `translation/`) unless overridden via `MOX_MODEL_DIR`.

Uninstalling: drag `Mox.app` to the Trash; delete
`~/Library/Application Support/mox/` to remove models, settings and history.

## CI secrets

The release workflow reads these repository secrets when present and falls
back to an unsigned build otherwise:

| Secret | Purpose |
| --- | --- |
| `MACOS_CERTIFICATE_P12` | base64 Developer ID certificate |
| `MACOS_CERTIFICATE_PASSWORD` | certificate password |
| `MACOS_SIGNING_IDENTITY` | certificate common name |
| `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_PASSWORD` | notarization |
