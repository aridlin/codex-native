# Codex Native companion

This is a native Android client and a small Go relay for the Rust desktop app. The desktop must be provisioned by the operator of a relay. The binaries target the private relay at `het.aridlin.pl`. There is no public enrollment service.

## Trust and access

Both apps connect outward over HTTPS. The relay authenticates the desktop with a separate host credential, matches a random channel and forwards bytes. A second TLS 1.3 connection terminates on the Linux computer. Android pins its self-signed certificate using the desktop invitation. The relay sees the channel, connection metadata and traffic sizes. It has no application decryption key.

Linux generates a local certificate with OpenSSL. Install `qrencode` for the QR image. The disposable invitation includes the channel, certificate fingerprint and a random invitation code. Compare the six digits on the laptop and phone before accepting. A pairing can authorize new tasks and review requests in your Codex workspace. Only pair your own device.

Android stores a random device credential encrypted using Android Keystore. Linux stores its digest and connection preference by Codex user and workspace in the private companion directory. Quitting the app stops network access. Forgetting the phone removes the credential digest. To rotate the relay credential, replace both private host files and restart both the service and desktop.

## Private relay

For a separate deployment, change the relay hostname in `src/companion/wire.rs` and `companion/android/src/pl/aridlin/codex/Tunnel.java` and build both clients. Run the following in `companion/relay` with Go 1.23 or newer.

```sh
go test ./...
go build -trimpath -o relay .
```

The sample systemd unit expects the binary at `/usr/local/lib/codex-native-relay/relay`. Generate 32 random bytes as 64 lowercase hex characters with a secure random generator. Put a single line of the form `CODEX_RELAY_HOST=<hex>` in both `/etc/codex-native-relay/host.env` on the server and `$XDG_CONFIG_HOME/codex-native/companion/host.env` on Linux. The default configuration root is `~/.config`. Use mode 0700 directories and mode 0600 files. Keep this credential off the phone. Serve the relay over HTTPS with HTTP/1.1 upgrade support and avoid logging headers. Example Caddy route inside the site block

```caddy
handle /codex-native/v1/connect {
    reverse_proxy 127.0.0.1:39157
}
```

## Android build

Use JDK 21, `zip`, Android SDK platform 35 and build tools 35.0.1. Set `ANDROID_HOME` and run `bash companion/android/build.sh`. This defaults to an isolated local test signer. Set `OUT` outside the checkout, `SIGNING_KEY` to a persistent private signing keystore and `APK_PASSWORD` through the build environment for distribution. Supply increasing `VERSION_CODE` and `VERSION_NAME` values for updates. Never commit keystores, host files or invitations.

The APK requires Android 10 or later. It uses Android's system file picker and needs no shared storage permission. For pairing and controls, see [Phone access](../README.md#phone-access).
