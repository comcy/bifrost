# bifrost
Move beyond boundaries. Control all devices.

![Bifröst](hero.png)

Eine Maus und Tastatur für mehrere Rechner (wie Synergy).
**Stand: Schritt 1b** – Linux (Wayland) steuert Linux. Ein Client gleichzeitig, Rand fest rechts.

## Voraussetzungen

- Linux mit Wayland. Getestet nur mit KDE Plasma 6.8, andere Desktops ungetestet.
- `xdg-desktop-portal` + Backend des Desktops, mit `InputCapture` (Server) bzw. `RemoteDesktop` (Client).
- Build: aktuelles stable Rust ([rustup](https://rustup.rs), getestet mit 1.95), `gcc`, `cmake`.

## Aufsetzen (Entwickler und Tester)

```sh
git clone git@github.com:comcy/bifrost.git && cd bifrost
cargo build --release          # Binary: target/release/bifrost
cargo test                     # 3 Tests
```

## Zwei Rechner verbinden

**Server** = Rechner mit Maus und Tastatur, **Client** = der gesteuerte Rechner.
Beide prüfen den Fingerprint des anderen, ohne gegenseitiges Eintragen kommt keine Verbindung zustande.

```sh
# 1. Auf beiden Rechnern: Fingerprint anzeigen (legt beim ersten Mal ein Zertifikat an)
bifrost id

# 2. Server (Fingerprint des CLIENTS eintragen), Port 24800 in der Firewall freigeben
bifrost server <client-fingerprint>

# 3. Client (Adresse des Servers + Fingerprint des SERVERS)
bifrost client 192.168.1.10:24800 <server-fingerprint>
```

Beide Seiten zeigen einen KDE-Dialog (Server: Eingaben abfangen, Client: Eingaben senden), bestätigen.
Dann Maus an den **rechten Bildschirmrand** des Servers schieben: Maus und Tastatur steuern nun den Client,
der Zeiger erscheint am linken Rand auf gleicher Höhe.
Zurück: Zeiger am Client **nach links aus dem Bildschirm schieben**, oder **`Scroll Lock`**. Spätestens nach 30 s passiert es automatisch.
Bricht die Verbindung ab, lässt der Client alle gedrückten Tasten los.

| Befehl | Zweck |
|---|---|
| `bifrost id` | Fingerprint dieses Rechners |
| `bifrost server <client-fp> [listen]` | Server, Standard `0.0.0.0:24800` |
| `bifrost client <host:port> <server-fp>` | Client, tippt die Eingaben des Servers |

## Dateien und Sicherheit

- Schlüssel und Zertifikat: `~/.config/bifrost/` (`key.der` nur für dich lesbar). Zweite Identität auf demselben Rechner: `XDG_CONFIG_HOME=/pfad bifrost …`.
- Neue Identität = `~/.config/bifrost/` löschen, dann Fingerprint auf dem Gegenüber neu eintragen.
- Verbindung: TLS 1.3, gegenseitig, nur bekannte Fingerprints. Tastencodes werden nie geloggt.

## Entwickeln

```sh
cargo fmt && cargo clippy --all-targets && cargo test
```

| Datei | Inhalt |
|---|---|
| `src/main.rs` | CLI |
| `src/server.rs` | Eingaben abfangen (InputCapture-Portal + libei) und senden |
| `src/client.rs` | empfangen, Heartbeat |
| `src/inject.rs` | Eingaben einspielen (RemoteDesktop-Portal + libei), gedrückte Tasten merken |
| `src/tls.rs` | Identität, Fingerprint-Pinning |
| `src/screen.rs` | Bildschirmgröße, Zeiger-Verfolgung für den Rückweg |
| `src/protocol.rs` | Wire-Format (9 Bytes je Event) |
