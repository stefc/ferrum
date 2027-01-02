# Modell-Token-Nutzungsreport – Dezember 2026

## Datenbasis

- **Zeitraum (Dezember 2026):** `2026-12-19 06:19` bis `2026-12-31 20:32` CET (identisch zu UTC, `0`
  Grenzzeilen)
- **Verfügbarer Gesamtbestand:** `282` lokale `transcript_full.jsonl`-Dateien (`2026-12-19 06:19` bis
  `2027-01-02 17:33` CET; keine Sessions ohne Voll-Transkript). Für den **01.–18. Dezember 2026** liegen
  aktuell keine lokalen Transkripte vor.
- **Dezember-Sessions:** `185` (`184` mit Token-Einträgen; Haupt- und Subagent-Sessions gemeinsam, da das
  Log-Format nicht zwischen beiden trennt)
- **Ausgewertete Einträge:** `10.520` Zeilen mit Token-Werten (`10.481` `PLANNER_RESPONSE` mit `model`,
  `39` `CHECKPOINT` mit `source = SYSTEM` ohne `model`-Feld)
- **Qualitätsprüfung:** `0` doppelte `(conv_id, response_id)`-Paare, `0` `PLANNER_RESPONSE`-Zeilen ohne
  Token-Werte
- **Einheit & Rundung:** Alle Token-Werte sind in **Millionen (`Mio.`)** angegeben und **auf 1
  Nachkommastelle aufgerundet** (`ceil(tokens / 100_000) / 10`, `0 -> 0,0`). Die `Summe`-Zeile sowie
  `Input + Output` und `Gesamt` werden jeweils aus den exakten Rohwerten aufgerundet; daher können sich
  Einzelzeilen leicht von der Summenzeile unterscheiden.
- **Einschränkung:** `cache_read_tokens` machen **94,37 %** des Gesamtvolumens aus. Kosten, Preise oder
  Quoten-Gewichtungen sind in den Logs nicht enthalten.

## Zusammenfassung nach Modellfamilie (19.–31.12.2026)

![Modell-Token-Verbrauch nach Modellfamilie – Dezember 2026](../../assets/december-model-token-pie.png)

| Modellfamilie | Calls | Input (Mio.) | Output (Mio.) | Input + Output (Mio.) | Anteil I/O | Cache Read (Mio.) | Gesamt (Mio.) | Anteil Gesamt |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **Gemini Helium** | 4.227 | 52,0 | 5,6 | 57,6 | 47,09 % | 815,6 | 873,2 | 40,25 % |
| **Gemini 4 Neon** | 3.564 | 27,7 | 4,2 | 31,8 | 26,02 % | 766,0 | 797,8 | 36,77 % |
| **Gemini 4 Carbon** | 2.094 | 22,8 | 3,9 | 26,7 | 21,78 % | 396,9 | 423,5 | 19,52 % |
| **Gemini 4 Hydrogen** | 381 | 2,5 | 0,3 | 2,8 | 2,24 % | 39,1 | 41,9 | 1,93 % |
| *`CHECKPOINT` (ohne `model`)* | 39 | 1,5 | 0,3 | 1,7 | 1,38 % | 15,5 | 17,2 | 0,79 % |
| **Claude Opus 5.5** | 191 | 1,6 | 0,2 | 1,7 | 1,33 % | 13,7 | 15,4 | 0,71 % |
| **Claude Sonnet 5.5** | 24 | 0,2 | 0,1 | 0,2 | 0,16 % | 0,7 | 0,9 | 0,04 % |
| **Summe** | **10.520** | **108,0** | **14,3** | **122,2** | **100,00 %** | **2.047,3** | **2.169,5** | **100,00 %** |

## Aufschlüsselung nach exakter Modell-ID (sortiert nach Gesamtvolumen)

| Modell-ID | Calls | Sessions | Input (Mio.) | Output (Mio.) | Input + Output (Mio.) | Cache Read (Mio.) | Gesamt (Mio.) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `gemini-4-neon-medium` | 1.736 | 23 | 11,8 | 1,9 | 13,7 | 385,5 | 399,1 |
| `gemini-helium-xhigh` | 1.245 | 14 | 11,1 | 2,0 | 13,1 | 335,7 | 348,7 |
| `gemini-4-carbon-high` | 1.377 | 31 | 15,2 | 2,7 | 17,8 | 290,8 | 308,6 |
| `gemini-helium-medium` | 1.765 | 45 | 21,8 | 2,2 | 24,0 | 283,2 | 307,2 |
| `gemini-4-neon-xhigh` | 735 | 3 | 5,7 | 1,2 | 6,8 | 196,3 | 203,0 |
| `gemini-helium-high` | 877 | 10 | 16,8 | 1,3 | 18,1 | 178,0 | 196,1 |
| `gemini-4-neon-high` | 633 | 7 | 6,6 | 0,9 | 7,5 | 151,9 | 159,3 |
| `gemini-4-carbon-low` | 383 | 13 | 3,6 | 0,6 | 4,2 | 58,5 | 62,6 |
| `gemini-4-carbon-medium` | 334 | 14 | 4,1 | 0,7 | 4,8 | 47,7 | 52,4 |
| `gemini-4-neon-low` | 460 | 16 | 3,7 | 0,3 | 4,0 | 32,6 | 36,5 |
| `gemini-4-hydrogen-low` | 183 | 8 | 1,5 | 0,1 | 1,6 | 24,3 | 25,8 |
| `gemini-helium-low` | 340 | 18 | 2,3 | 0,2 | 2,5 | 18,8 | 21,3 |
| `<missing>` (`CHECKPOINT`) | 39 | 23 | 1,5 | 0,3 | 1,7 | 15,5 | 17,2 |
| `gemini-4-hydrogen-medium` | 163 | 4 | 0,9 | 0,2 | 1,1 | 14,7 | 15,7 |
| `claude-opus-5-5-medium` | 191 | 9 | 1,6 | 0,2 | 1,7 | 13,7 | 15,4 |
| `claude-sonnet-5-5-low` | 24 | 3 | 0,2 | 0,1 | 0,2 | 0,7 | 0,9 |
| `gemini-4-hydrogen-tiered-high` | 35 | 8 | 0,2 | 0,1 | 0,2 | 0,3 | 0,4 |
| **Summe** | **10.520** | **185** | **108,0** | **14,3** | **122,2** | **2.047,3** | **2.169,5** |

## Auffälligkeiten

- **Ungecachete Tokens (`Input + Output`):** Fast die Hälfte (`47,09 %`, `57,6 Mio.`) entfällt auf **Gemini
  Helium** (vor allem `medium`, `high` und `xhigh`), gefolgt von **Gemini 4 Neon** (`26,02 %`, `31,8 Mio.`)
  und **Gemini 4 Carbon** (`21,78 %`, `26,7 Mio.`).
- **Modell-ID `gemini-4-hydrogen-tiered-high`:** Taucht in `8` Sessions (`35` Calls, `0,4 Mio.` gesamt)
  auf, ist in [llm.md](llm.md) aber noch nicht als eigener Eintrag geführt.
- **`CHECKPOINT`-Einträge:** Die `39` Einträge ohne `model`-Feld stammen aus automatischen
  Context-Compactions (`source = SYSTEM`).
