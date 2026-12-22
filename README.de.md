# Renovo

*Give your files a new name.*

[English](README.md) · **Deutsch**

Benennt Filme, Serien, Musik, Fotos und beliebige andere Dateien um. Zuerst zeigt Renovo, wie jede Datei heissen würde; geändert wird erst nach deiner Bestätigung, und jede Umbenennung lässt sich zurücknehmen.

Version 1.0, geschrieben in Rust. Desktop-App (Tauri) für Windows, macOS und Linux, dazu das Kommandozeilenwerkzeug `renovo`. Oberfläche auf Deutsch und Englisch. Alle Änderungen: [CHANGELOG.md](CHANGELOG.md).

Bis Version 0.8 hiess die App File Renamer. Einstellungsordner, Verlauf und Update-Quelle bleiben gleich, und eine installierte Kopie aktualisiert sich selbst. Das Kommandozeilenwerkzeug hiess `file-renamer`; dieser Name funktioniert vorerst weiter und verweist auf `renovo`.

## Was Version 1.0 kann

| Bereich | Woher die Namen kommen |
| --- | --- |
| Filme | Titel und Jahr von TMDb (eigener, kostenloser Schlüssel nötig) |
| Serien | Staffel, Folge und Folgentitel von TVmaze (ohne Schlüssel), TMDb oder TheTVDB (Schlüssel und Abo) |
| Musik | Tags in MP3, FLAC, M4A, OGG, Opus, WAV und weiteren; ohne Tags am Klang (AcoustID) |
| Fotos | Aufnahmedatum und Kamera aus den EXIF-Daten, sonst das Dateidatum |
| Alle Dateien | Regeln: Text ersetzen (auch mit regulären Ausdrücken), Schreibweise, einfügen, entfernen, nummerieren |
| Prüfsummen | SFV (CRC32), MD5, SHA-1, SHA-256 berechnen, als Datei speichern und prüfen |

Dazu in allen Bereichen:

- Vorschau mit Markierung der Wörter, die neu in den Namen kommen
- Umbenennen, Kopieren, Hardlink oder symbolische Verknüpfung, oder nur testen
- Zielordner und Unterordner über die Vorlage (`/` beginnt einen Ordner)
- Erkennung belegter und doppelter Namen: überspringen, nummerieren oder ersetzen. Eine ersetzte Datei kommt in den Papierkorb; auf Laufwerken ohne Papierkorb (Netzlaufwerk, USB-Stick) wird nicht ersetzt, ausser eine Einstellung (im Terminal `--no-trash`) erlaubt es: Dann wird die vorhandene Datei dort endgültig gelöscht
- Verlauf mit Rückgängig für jede Umbenennung und jede Spuränderung, auch nach einem Neustart. Eine Datei, die eine Umbenennung ersetzt oder «Spuren» neu geschrieben hat, kommt aus dem Papierkorb zurück (Windows und Linux)
- Untertitel behalten Sprache und Art (`Film.de.srt`, `Film.de.forced.srt`)
- Titel, Staffel und Jahr aus dem Ordnernamen, wenn sie im Dateinamen fehlen (`Inception (2010)/movie.mkv`, `Dark/Staffel 2/E05.mkv`)
- Serien ohne `S01E02` im Namen: laufende Nummer (`One Piece - 1071`), Staffel und Folge zusammengeschrieben (`Game of Thrones - 301`) oder Sendedatum (`The.Daily.Show.2024.03.14`)
- Serien werden auch über ihre anderen Titel gefunden (`Haus des Geldes` ist «La Casa de Papel»)
- Auswahl zwischen mehreren Treffern: Unter jedem neuen Namen steht, was gefunden wurde. Ein Klick darauf zeigt die anderen Treffer und sucht auf Wunsch nach einem anderen Titel. Die Wahl gilt für alle Dateien mit demselben Titel.
- Episodenliste: «Folge ändern» unter einer Seriendatei zeigt alle Staffeln und Folgen der Serie. Eine Folge lässt sich von Hand zuordnen, wenn der Dateiname keine oder die falsche nennt; Untertitel neben dem Video ziehen mit.
- Fehlende Folgen: Unter der Liste steht pro Serie, welche gesendeten Folgen einer Staffel nicht unter den Dateien sind (im Terminal nach der Vorschau)
- Unsichere Treffer werden erst nach deiner Bestätigung umbenannt, zum Beispiel `Dune.mkv` ohne Jahr (1984 oder 2021) oder «One Piece» (Anime oder Realserie)
- Eintrag im Kontextmenü des Windows-Explorers (in den Einstellungen einschalten): Ein Rechtsklick auf einen Ordner öffnet ihn in Renovo. Unter Windows 11 steht er unter «Weitere Optionen anzeigen».
- Vorlagen können nennen, was in der Videodatei steckt: Auflösung, Codecs, Tonkanäle und Tonsprachen, zum Beispiel `Dune (2021) 1080p H265 DE+EN.mkv`
- Überwachte Ordner (in den Einstellungen einrichten): Was dort neu ankommt, wird von selbst umbenannt und auf Wunsch in einen Zielordner verschoben, kopiert oder verlinkt, solange Renovo geöffnet ist. Eine Datei wird erst angefasst, wenn sie fertig geschrieben ist. Unsichere Treffer bleiben liegen, bis du sie bestätigst.
- Auf Wunsch läuft Renovo nach dem Schliessen des Fensters als Symbol neben der Uhr weiter und startet mit Windows, damit die überwachten Ordner ohne dein Zutun betreut werden (beides in den Einstellungen)
- Musik ohne Tags: Dateien, denen Titel oder Interpret in den Tags fehlt, werden am Klang erkannt (akustischer Fingerabdruck, Abfrage bei AcoustID.org) und wie getaggte benannt. Nötig ist ein eigener, kostenloser AcoustID-Schlüssel, einzutragen in den Einstellungen; vorhandene Tags werden nie übersteuert.
- Untertitel: Die Ansicht «Untertitel» (im Terminal: `renovo subtitles`) sucht auf OpenSubtitles.com passende Untertitel und speichert sie neben dem Video als `Film.de.srt`. Sprachen und ihre Reihenfolge bestimmst du; vorhandene Dateien werden nie überschrieben. Nötig ist ein eigener, kostenloser API-Schlüssel von opensubtitles.com, einzutragen in den Einstellungen.
- Episodenlisten: Die ganze Liste einer Serie oder die Folgen, die in deinen Dateien fehlen, lassen sich als CSV, JSON, Markdown oder Text speichern (im Terminal: `renovo episodes`).
- Archive entpacken: Die Ansicht «Entpacken» (im Terminal `renovo extract`) entpackt ZIP, 7z und RAR, auch RAR in mehreren Teilen und Archive mit Passwort. Vorhandene Dateien werden nie überschrieben; auf Wunsch kommt das entpackte Archiv in den Papierkorb. Überwachte Ordner können Ankommendes entpacken und danach umbenennen.
- Ton- und Untertitelspuren: Die Ansicht «Spuren» (im Terminal `renovo tracks`) ordnet die Spuren vieler MKV-Dateien auf einmal um, entfernt Spuren und setzt Standard, Erzwungen, Sprache und Name. Du richtest die erste Datei ein; alle Dateien mit denselben Spuren folgen, andere bleiben unberührt. Oder du speicherst eine Vorlage mit Regeln nach Sprache («Deutsch zuerst, dann Englisch; deutsche Untertitel erzwungen») und wendest sie auf ganze Staffeln an, auch wenn einzelne Folgen andere Spuren haben. Ändern sich nur Markierungen, Sprache oder Name, werden die Dateien an Ort und Stelle angepasst. Ändert sich die Reihenfolge, wird jede Datei neu geschrieben und das Original kommt in den Papierkorb (oder bleibt, wenn ein Zielordner gewählt ist). Nötig ist [MKVToolNix](https://mkvtoolnix.download/); es wird von selbst gefunden, sonst seinen Ordner in den Einstellungen eintragen.
- Platzhalter erklären sich: Fährst du mit der Maus über einen Platzhalter unter der Namensvorlage, steht dort, wofür er steht
- Updates in den Einstellungen: «Nach Updates suchen» fragt die Release-Seite ab; ein Klick lädt die neue Version, prüft ihre Signatur und startet neu. Auf Wunsch auch Beta-Versionen (siehe [Updates](#updates))
- Bricht ein Durchgang ab, bleibt das bereits Umbenannte im Verlauf und lässt sich rückgängig machen
- Eine kurze Einführung beim ersten Start fragt nach den Schlüsseln und sucht MKVToolNix; alles steht auch in den Einstellungen
- Absturzberichte: Nach einem Absturz zeigt die App den Bericht beim nächsten Start, zum Kopieren oder als Meldung auf GitHub. Gesendet wird nichts von selbst. Einstellungen → System → «Problem melden»

## Namensvorlagen

| Schreibweise | Bedeutung |
| --- | --- |
| `{n}` | Wert einsetzen |
| `{s:02}` | Zahl mit führenden Nullen |
| `{date:%Y-%m-%d}` | Datum formatieren |
| `{n\|upper}` | Filter: `upper`, `lower`, `title`, `trim`, `ascii`, `dots`, `underscores`, `replace(a,b)`, `first(n)`, `pad(n)` |
| `{n\|replace(:,)}` | Doppelpunkt weglassen: «Mission Impossible» statt «Mission - Impossible» |
| `[ ({y})]` | Gruppe entfällt, wenn ein Wert darin fehlt |
| `/` | neuer Ordner |

Werte je Bereich:

- Filme: `n` Titel, `y` Jahr, `original` Originaltitel
- Serien: `n` Serie, `s` Staffel, `e` Folge, `t` Folgentitel, `S00E00` (ergibt `S01E03`) oder `s00e00` (ergibt `s01e03`), `sxe`, `y`, `airdate`
- Musik: `artist`, `albumartist`, `album`, `title`, `track`, `disc`, `year`, `genre`
- Fotos: `date`, `camera`, `make`
- Videos: `vf` Bildformat (`1080p`), `resolution` (`1920x800`), `vc` Videocodec (`H265`), `ac` Tonformat (`EAC3`), `channels` (`5.1`), `lang` Tonsprachen (`de+en`). Gelesen wird aus MKV, WebM, MP4, M4V und MOV; bei anderen Dateien zählt, was im Dateinamen steht. Untertitel übernehmen die Werte ihres Videos.
- Überall: `fn` bisheriger Name, `ext`, `folder`, `i` laufende Nummer, `modified` Änderungsdatum

Beispiele: `{n} ({y})`, `{n} ({y})[ {vf}][ {vc}][ {lang|upper}]`, `{n}/Staffel {s:02}/{n} - {S00E00} - {t}`, `{albumartist}/{album}/{track:02} {title}`, `{date:%Y}/{date:%Y-%m-%d %H.%M.%S}`.

## Kommandozeile

```bash
renovo rename "D:\Filme" --mode movie --action test
```

```bash
renovo rename "D:\Serien\Dark" --mode series --format "{n}/Staffel {s:02}/{n} - {S00E00} - {t}"
```

```bash
renovo rename "D:\Musik" --mode music --recursive --format "{albumartist}/{album}/{track:02} {title}"
```

```bash
renovo rename "D:\Scans" --replace "scan_=Beleg " --number
```

```bash
renovo rename "D:\Filme\Dune.mkv" --mode movie --id 841
```

Bei einem unsicheren Treffer nennt die Vorschau die Möglichkeiten mit ihrer Nummer. `--id` legt den Treffer fest, `--accept-unsure` nimmt jeweils den ersten.

```bash
renovo watch "D:\Downloads\Serien" --mode series --output "E:\Serien" --action hardlink
```

`watch` läuft, bis du es mit Strg+C beendest, und sieht alle 30 Sekunden nach. Ohne Ordner überwacht es die Ordner aus den Einstellungen der App. Es überwacht immer nur ein Programm: entweder die App oder die Kommandozeile.

```bash
renovo subtitles "D:\Movies" --recursive --lang de,en
```

Holt für jedes Video, das noch keinen hat, einen Untertitel in der ersten der Sprachen, die angeboten wird. `--list` zeigt nur das Angebot. Den Schlüssel einmal setzen mit `renovo config set opensubtitles-key <KEY>`.

```bash
renovo episodes "Dark" --season 1 --output dark.csv
```

Speichert die Episodenliste einer Serie; die Dateiendung bestimmt das Format (`.csv`, `.json`, `.md`, `.txt`). Ohne `--output` wird die Liste ausgegeben.

```bash
renovo extract "D:\Downloads" --recursive --delete
```

Entpackt jedes Archiv im Ordner neben sich selbst und legt es in den Papierkorb, sobald es vollständig entpackt ist. `--password` öffnet geschützte Archive, `--output` setzt einen anderen Zielordner.

```bash
renovo tracks "D:\Serien\Dark\Staffel 1"
```

Zeigt die Spuren der ersten Datei mit ihren Nummern und wie viele Dateien dieselben Spuren haben.

```bash
renovo tracks "D:\Serien\Dark\Staffel 1" --order 2,1,4,3 --default 2,4 --forced none --drop 5
```

Tauscht die beiden Tonspuren und die beiden Untertitel, macht Spur 2 und 4 zum Standard, nimmt allen Untertiteln «Erzwungen» weg und entfernt Spur 5, in allen Dateien mit denselben Spuren. Die genannten Spuren tauschen nur die Plätze, die sie schon hatten; die Bildspur bleibt vorne. `--lang 2=de` und `--name 2=Deutsch` setzen Sprache und Name, `--output` schreibt die geänderten Dateien in einen anderen Ordner und lässt die Originale stehen.

```bash
renovo presets save "Deutsch zuerst" --audio de+default,en --subtitles de~forced+forced,de --other-subtitles drop
renovo tracks "D:\Serien" --recursive --preset "Deutsch zuerst"
```

Eine Vorlage ordnet nach Sprache statt nach Position und passt deshalb auch zu Dateien, deren Spuren etwas abweichen. Jede Regel lautet `SPRACHE[~NAME]` mit `+default`, `+forced` oder `+drop`: `de` nimmt auch `de-CH` und `ger`, `~forced` nur Spuren, deren Name «forced» enthält, `*~Kommentar+drop` entfernt jede Kommentarspur. Die Spuren kommen in der Reihenfolge der Regeln; `--other-audio` und `--other-subtitles` (`keep` oder `drop`) entscheiden über den Rest. Eine Regel, die nichts findet, wird übersprungen und angezeigt. `presets list` zeigt die gespeicherten Vorlagen, `presets remove NAME` löscht eine. Die App nutzt dieselben Vorlagen (Ansicht «Spuren», «Nach Vorlage»).

```bash
renovo undo
```

```bash
renovo check create "D:\Filme" --algo sha256
```

```bash
renovo config set tmdb-key DEIN_SCHLUESSEL
```

`renovo --help` zeigt alle Befehle.

## TMDb-Schlüssel

Für Filme braucht Renovo deinen eigenen Schlüssel: Konto auf themoviedb.org anlegen, dann Einstellungen, API. Der Schlüssel wird nur lokal in den Einstellungen gespeichert. Dieses Produkt nutzt die TMDb-API, ist aber nicht von TMDb unterstützt oder zertifiziert.

## TheTVDB

Serien können auch von TheTVDB kommen. Dafür braucht es einen API-Schlüssel (thetvdb.com, Dashboard, API Keys) und bei den meisten Schlüsseln die PIN eines kostenpflichtigen Abos. Beides in den Einstellungen eintragen und TheTVDB als Quelle für Serien wählen, oder auf der Kommandozeile:

```bash
renovo config set tvdb-key DEIN_SCHLUESSEL
```

```bash
renovo config set tvdb-pin DEINE_PIN
```

```bash
renovo config set series-source tvdb
```

Metadaten von [TheTVDB](https://thetvdb.com). Ergänze dort gern fehlende Angaben oder schliesse ein Abo ab.

## Portable Version

Für Windows gibt es neben den Installern ein ZIP (`File.Renamer_…_x64-portable.zip`). Entpacken, `File Renamer.exe` (die Programmdatei behält diesen Namen) starten, fertig; installiert wird nichts. Im Ordner liegt auch das Kommandozeilenwerkzeug `renovo.exe` (und unter dem alten Namen `file-renamer.exe`).

Die Datei `portable.txt` neben dem Programm schaltet den portablen Betrieb ein: Einstellungen, Verlauf und die Daten der Oberfläche liegen dann im Unterordner `data`. Der Ordner muss deshalb beschreibbar sein, also nicht unter `C:\Program Files` liegen. Voraussetzung ist die WebView2-Laufzeit von Microsoft, die bei Windows 11 und aktuellem Windows 10 dabei ist.

Unter Linux läuft das AppImage ohne Installation, unter macOS die App aus dem `.app.tar.gz`.

## Updates

In den Einstellungen sucht «Nach Updates suchen» nach einer neueren Version. Gibt es eine, lädt «Version … installieren» sie von der Release-Seite auf GitHub, prüft ihre Signatur und startet Renovo neu. Auf Wunsch sucht die App bei jedem Start und zeigt einen Hinweis, wenn es eine neue Version gibt; ein Klick auf den Hinweis startet das Update. Installiert wird immer erst, wenn du es auslöst.

- Windows (mit `setup.exe` oder `.msi` installiert), macOS und das AppImage unter Linux aktualisieren sich selbst.
- Die portable Version und Linux-Pakete (`.deb`, `.rpm`) zeigen nur an, dass es eine neue Version gibt, und öffnen die Release-Seite. Portabel: neues ZIP entpacken und den Ordner `data` übernehmen.
- Versionen vor 0.6 kennen die Update-Funktion nicht; dort einmal von Hand auf 0.6 oder neuer wechseln.
- «Beta-Versionen anbieten» bietet auch Testversionen an (Vorabversionen auf GitHub). Erscheint die fertige Version mit derselben Nummer, ersetzt sie die Beta. Schaltest du es wieder aus, behältst du die Beta, bis eine neuere fertige Version erscheint.

## Selbst bauen

Voraussetzung: [Rust](https://rustup.rs) und Node.js. Unter Linux zusätzlich die [Tauri-Bibliotheken](https://tauri.app/start/prerequisites/).

```bash
cargo test -p file-renamer-core -p file-renamer-cli
```

```bash
cargo build --release -p file-renamer-cli
```

```bash
npx @tauri-apps/cli@2 build
```

Die Installer liegen danach unter `target/release/bundle`. Weil sich die App selbst aktualisieren kann, verlangt dieser Schritt den Signierschlüssel in `TAURI_SIGNING_PRIVATE_KEY`; ohne ihn baut `npx @tauri-apps/cli@2 build --no-bundle` das Programm ohne Installer. Auf GitHub baut der Workflow „Installers“ sie für Windows, macOS und Linux, sobald ein Tag wie `v0.1.0` gepusht wird. Von Hand auf einem Branch mit einer Beta-Nummer wie `0.8.0-beta.1` gestartet, veröffentlicht er diesen Branch stattdessen als Beta (Vorabversion).

## Aufbau

- `crates/core`: Namenserkennung, Vorlagen, Regeln, Quellen, Verlauf, Prüfsummen
- `crates/cli`: Kommandozeile
- `src-tauri`: Desktop-App, dünne Schicht über dem Kern
- `ui`: Oberfläche (HTML, CSS, JavaScript ohne Build-Schritt)

## Installation mit winget

```powershell
winget install PurpleProgrammer.Renovo
```

Verfügbar, sobald das Paket für 1.0 in den Windows-Paketmanager aufgenommen ist.

## Geplant

- Signierte Windows-Installer (SignPath Foundation), damit SmartScreen nicht mehr warnt
- Anime (AniDB)

## Lizenz

Renovo steht unter der [MIT-Lizenz](LICENSE). Die Schriften in `ui/fonts` behalten ihre eigene Lizenz (SIL Open Font License).

## Herkunft

Renovo ist eine eigenständige Neuentwicklung. Der Funktionsumfang orientiert sich an verbreiteten Umbenennungswerkzeugen; Code, Grafiken und Texte anderer Programme sind nicht enthalten. Schriften: Instrument Sans und IBM Plex Mono (SIL Open Font License, siehe `ui/fonts`). RAR-Archive werden mit dem UnRAR-Quelltext von Alexander Roshal gelesen; er darf zum Entpacken von RAR-Archiven verwendet werden, aber nicht, um einen RAR-kompatiblen Packer zu bauen.
