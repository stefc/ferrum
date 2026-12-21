# Mitwirken an ϜerrumΩΣ

Vielen Dank für dein Interesse an **ϜerrumΩΣ**! Egal ob Bug-Report, Doku-Verbesserung, Treiber-Code oder Hardware-Test auf einem Legacy-MacBook – Beiträge sind willkommen.

## Grundregeln für die Entwicklung

1. **QEMU zuerst:** Entwickle und teste Änderungen immer zuerst in QEMU mit OVMF (`make run`), bevor sie auf echter Hardware laufen.
2. **Frühes Logging:** Auf echter Hardware gibt es bei Abstürzen oft kein Bild – sorge bei neuen Kernel-Features für nachvollziehbare Ausgaben.
3. **Sicherheit auf echter Hardware:** Teste Massenspeicher-Code **niemals** schreibend auf dem produktiven macOS-Volume. Nutze einen separaten USB-Stick oder eine dedizierte Testpartition und erstelle vorher ein Backup.
4. **Kleine, lauffähige Schritte:** Jeder Sprint endet mit einem lauffähigen Stand, der in Git getaggt wird.

## Workflow

1. Repository forken und einen Feature-Branch anlegen (`git checkout -b feature/kurzbeschreibung`).
2. Änderungen vornehmen und möglichst Unit-Tests auf dem Host ergänzen (`ferrum-common`, Parser, Logik).
3. Vor dem Pull Request lokal prüfen:
   ```bash
   make fmt
   make test
   make check
   make clippy
   ```
4. Pull Request öffnen und dabei kurz beschreiben:
   - Bezug zum Sprint / Milestone (`docs/roadmap.md`)
   - Getestete Umgebung (QEMU und/oder echtes Zielgerät, z. B. A1278 `MacBookPro8,1`)

## Hardware-Tests melden

Tests auf Zielgeräten (**A1278**, **A1425**, **A1502**, **A1708**, **A1181**) sind besonders wertvoll! Nutze dafür gerne das Issue-Template für Fehlerberichte oder Feature-Vorschläge und gib das genaue Modell (z. B. `MacBookPro9,2`) an.

## Lizenzhinweis

Mit dem Einreichen eines Pull Requests erklärst du dich damit einverstanden, dass dein Beitrag unter der Doppellizenz des Projekts (`MIT OR Apache-2.0`) veröffentlicht wird.
