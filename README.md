# bifrost
Move beyond boundaries. Control all devices.

![Bifröst](hero.png)

Eine Maus und Tastatur für mehrere Rechner (wie Synergy).
**Stand: Schritt 1a** – der Client gibt empfangene Events nur aus, er steuert noch nichts.

## Voraussetzungen

- Linux mit Wayland. Getestet nur mit KDE Plasma 6.8, andere Desktops ungetestet.
- `xdg-desktop-portal` + Backend des Desktops, mit `InputCapture` (Server) bzw. `RemoteDesktop` (Client).
- Build: aktuelles stable Rust ([rustup](https://rustup.rs), getestet mit 1.95), `gcc`, `cmake`.

## Aufsetzen (Entwickler und Tester)

```sh
git clone git@github.com:comcy/bifrost.git && cd bifrost
cargo build --release          # Binary: target/release/bifrost
cargo test                     # 2 Tests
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

Am Server den KDE-Dialog bestätigen, dann Maus an den **rechten Bildschirmrand** schieben:
Maus und Tastatur gehören nun dem Client-Terminal (Ausgabe dort).
`Esc` gibt sie zurück, spätestens nach 30 s passiert das automatisch.

Auf **einem** Rechner testen: beide Befehle mit `127.0.0.1:24800` und dem eigenen Fingerprint starten.

| Befehl | Zweck |
|---|---|
| `bifrost id` | Fingerprint dieses Rechners |
| `bifrost server <client-fp> [listen]` | Server, Standard `0.0.0.0:24800` |
| `bifrost client <host:port> <server-fp>` | Client (Dry-Run) |
| `bifrost inject` | Selbsttest: Zeiger im Quadrat + Shift |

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
| `src/main.rs` | CLI, `inject`-Selbsttest |
| `src/server.rs` | Eingaben abfangen (InputCapture-Portal + libei) und senden |
| `src/client.rs` | empfangen (Dry-Run) |
| `src/tls.rs` | Identität, Fingerprint-Pinning |
| `src/protocol.rs` | Wire-Format (9 Bytes je Event) |
