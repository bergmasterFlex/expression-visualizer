# TODOs

Stand 2026-09-22. Alles hier ist **Nachziehen an Kapitel 3 der Arbeit** — die Spezifikation
gilt, der Prototyp weicht ab. Die Arbeit geht durchgehend davon aus, dass es so implementiert
ist, wie Kapitel 3 es beschreibt; jede Abweichung unten ist also ein Fehler im Prototyp und
keine offene Entwurfsfrage.

Gefunden beim vollständigen Gegenlesen von Code gegen `03-concept-design.tex`
(siehe `../bsc-thesis/thesis-ch4-plan.md` §5 für die jeweilige Fundstelle in der Arbeit).

---

## 1. ~~[!] Das Volumen ist transient, wo es persistent sein muss~~ — erledigt

**Erledigt am 26.09.** Das Volumen ist jetzt eine gespeicherte Ausdehnung auf allen drei Achsen,
`grid_bounds()` gibt sie zurück statt sie abzuleiten, und sie wächst an genau zwei Stellen. Was
sich verschiebt, ist gegen sie geklemmt; was nirgendwo hin kann, wird verworfen. Die beiden
offenen Entscheidungen (1.6, 1.7) sind unten getroffen und begründet.

### Wie es sein soll

- Ein Volumen hat eine **gespeicherte** Ausdehnung, auf allen drei Achsen.
- Es wächst **nur durch explizite Handlungen**: einen Knoten anlegen, eine Zelle einfügen,
  eine Zeile einfügen. Das ist derselbe Satz, den `clamp_to_volume` für den Caret schon sagt —
  *„widening it is an explicit action, never a side effect of moving"* — nur gilt er dort für
  den Caret und sonst für nichts.
- **Bumping bleibt**: ein Edit darf kaskadierend verschieben, was im Weg steht. Aber die
  Kaskade endet **an der Volumengrenze** und schiebt nicht durch sie hindurch.

### Wie es jetzt ist

`LayoutGraph::extent: IVec3` ist die Ausdehnung, und `grid_bounds()` gibt sie zurück:

```rust
// src/layout.rs
pub fn grid_bounds(&self) -> Option<GridBounds> {
    self.sink_id()?;   // the one thing still asked of the nodes, and it is a
                       // yes-or-no question rather than a measure
    Some(GridBounds { min: IVec3::ZERO, max: self.extent })
}
```

Kein Knoten wird mehr gefragt, wie weit das Volumen reicht. Damit sind die drei Befunde
beantwortet:

- ~~**`extent` ist auf X/Y eine Untergrenze, keine Schranke.**~~ Sie ist jetzt auf allen drei
  Achsen die Schranke.
- ~~**Z ist überhaupt nicht gespeichert.**~~ Gespeichert, und `settle_sink` schreibt sie nicht mehr:
  der Sink wird auf die letzte Ebene gezogen, und ob das Volumen mitwachsen *darf*, ist die Frage
  des Edits und nicht die des Normalisierungslaufs.
- ~~**Der Verdrängungslauf weitet als Nebenwirkung.**~~ `move_node_delta` nimmt jetzt eine
  `Widening`-Politik: unter `Refused` ist es gegen beide Flächen geklemmt und verwirft einen Plan,
  der nicht hineinpasst, als Ganzes. Der Shove ist der einzige Aufrufer, der `Refused` verlangt.

**Zwei Türen, durch die das Volumen wächst, und keine dritte:**

1. `claiming_extent()` — wächst, um zu halten, was drinsteht. Bottom-up, nur nach aussen. Wird
   ausschliesslich von `GraphState::resettle()` gerufen, also von jedem Edit, der um Platz bittet.
2. Der Anspruch in `plus_empty_layer` — eine in leeren Raum geöffnete Ebene bewegt keinen Knoten,
   also ist dieser Anspruch der einzige Beleg, dass sie geöffnet wurde. `claiming_extent` kann
   messen, was sich bewegt *hat*; nicht, was sich nicht bewegen musste.

**Und zwei Prüfungen, denen ein Edit unterliegt, der nicht weiten darf** (`resettle_bounded`):
`within_extent()` und `footprints_settled()`. Die erste fängt die zwei Wege, auf denen eine
Verschiebung die ferne Fläche erreicht, ohne dorthin zu treten — ein Armstapel, der breiter
umpackt, und ein Sink, der nachgezogen wird. Die zweite fängt den Eindringling, den die Kaskade
nirgendwo hinschieben konnte: `settle_footprints` liest die unveränderte Position als „verweigert",
bricht ab und lässt ihn stehen. Zwei Knoten auf einer Zelle ist kein Layout, das man behält.

### Was sich dadurch am Bedienen ändert

Das ist keine offene Frage, sondern die Folge, und sie gehört aufgeschrieben, weil sie sich beim
ersten Ausprobieren wie ein Fehler anfühlen kann.

Der Caret war schon immer ans Volumen geklemmt (`clamp_to_volume`) — nur konnte er praktisch
überall hin, weil jeder Knoten das Volumen mitzog. Jetzt zieht keiner mehr, also gilt die Klemme
wirklich. Ein frisches Programm ist eine Zelle breit und eine hoch: um einen zweiten Knoten
**neben** den ersten zu setzen, wird erst eine Spalte geöffnet (`Return`), dann der Caret bewegt,
dann gebaut. Dasselbe für eine Zeile (`Shift+Return`).

Das ist genau der Satz aus „Wie es sein soll" — *eine Zelle einfügen, eine Zeile einfügen* —, nur
vorher nicht zu merken. Was **nicht** erst Platz braucht: einen Knoten anlegen, der von sich aus
breiter ist (ein Aufruf mit drei Eingängen beansprucht seine drei Spalten selbst), einen Arm
hinzufügen, einen Typ oder Namen setzen, eine Kante ziehen. Die weiten alle.

### Zu tun

- [x] `reserved_max: IVec2` → `extent: IVec3`, inklusives Maximum; `min` bleibt der Ursprung
      und ist ohnehin fix. Erledigt am 26.09.
- [x] `grid_bounds()` gibt diese Ausdehnung **zurück**, statt sie über die Footprints zu
      maximieren. Erledigt am 26.09., zusammen mit 1.4/1.5/1.6, weil es ohne sie Knoten ausserhalb
      ihres eigenen Volumens hinterlassen hätte.
- [x] Z aus der Ausdehnung lesen statt aus dem Sink. Der Sink *sitzt* jetzt auf der letzten Reihe,
      statt sie zu *definieren*. Erledigt am 26.09. — `grid_bounds` liest `extent.z` und fragt den
      Sink nur noch, *ob* es einen gibt; `plus_empty_layer`, `settle_sink` und
      `harmonize_match_sinks` schreiben `extent.z` mit, wenn sie den Sink bewegen.
- [x] Jede Stelle, die implizit weitete, explizit gemacht. Erledigt am 26.09., aber anders als
      hier vorgeschlagen: nicht jeder Insert-Weg schreibt `extent` selbst, sondern **eine** Funktion
      tut es für alle — `claiming_extent()`, gerufen von `GraphState::resettle()`. Damit ist die
      Antwort strukturell statt aufzählend: jeder andere Pfad *liest* die Ausdehnung und keiner
      schreibt sie, und das ist prüfbar (`grep`). `settle_sink` und `harmonize_match_sinks` haben
      ihre Zuweisungen verloren. Die eine Ausnahme ist `plus_empty_layer`, und sie ist notwendig:
      eine in leeren Raum geöffnete Ebene bewegt keinen Knoten, also gibt es nichts zu messen.
- [x] `move_node_delta` gegen die Ausdehnung klemmen, nicht nur gegen den Ursprung. Erledigt am
      26.09. Dabei zwei Dinge gefunden, die mehr als der Buchstabe des Punktes sind:
      **(a) Zellen statt Adresse.** Geklemmt wurde die *Position*. Am Ursprung geht das auf, weil
      jede Form von ihrer Ursprungszelle nach +X/+Y/+Z wächst; an der fernen Fläche nicht. Ein
      Aufruf legt seinen Körper über alle seine Eingänge, ein `Match` reicht bis hinter den
      tiefsten Zweig. Geklemmt wird jetzt gegen `node_footprint`, verschoben um den Zug.
      **(b) Die Sink-Reihe war auch nur gegen die Position geprüft.** `target_z >= sink_z` liess
      die *hintere* Zelle eines tiefen Knotens auf der Sink-Reihe landen; `settle_sink` zog den
      Sink dann nach hinten und weitete. Jetzt `target_z + span.z >= sink_z`.
- [x] **Entschieden am 26.09.: den Edit verweigern, still.** Wie vorgeschlagen, und an derselben
      Tür wie die Verweigerung am Ursprung — `outside_volume` prüft beide Flächen und verwirft den
      Plan als Ganzes.
      Beim Umsetzen kam heraus, dass die Tür allein nicht reicht, und das ist der Teil, der hier
      vorher fehlte: eine Verschiebung erreicht die ferne Fläche auch, **ohne dorthin zu treten**.
      Ein senkrechter Zug an einem Arm ist eine Änderung des Abstands darüber
      (`with_arm_gap_delta`), und der Stapel packt erst im Settle breiter um; und ein Eindringling,
      den die Kaskade nirgendwo hinschieben kann, bleibt einfach stehen, weil
      `settle_footprints` die unveränderte Position als „verweigert" liest und abbricht. Beides
      hinterlässt nichts, was am Plan zu sehen wäre. Deshalb prüft `resettle_bounded` **nach** dem
      Settle `within_extent()` und `footprints_settled()` und stellt sonst das Layout von vorher
      wieder her.
      Eine Abweichung von „still": die Verweigerung schreibt eine `debug!`-Zeile mit dem Grund.
      Auf dem Bildschirm sind eine Verweigerung und ein Fehler nicht zu unterscheiden — in beiden
      Fällen passiert nichts —, und das ist die eine Zeile, die sie auseinanderhält.
- [x] **Entschieden am 26.09.: weiten. Das Umformen eines Knotens ist die vierte explizite
      Handlung.** Betrifft drei Wege, nicht nur den einen: einen Typ deklarieren (Anker werden
      höher), einen Namen tippen (der Körper wird länger), eine Kante ziehen (der Zielanker nimmt
      die Höhe dessen an, was ankommt).
      **Begründung.** Ein Knoten ist so gross, wie sein Typ und sein Name ihn machen. Alle drei
      Handlungen sind ausdrückliche Handlungen *an einem Knoten* und keine Nebenwirkungen — was
      §1 ausschliesst, ist Wachstum, um das niemand gebeten hat, und keine davon ist das.
      Verweigern hätte drei Preise: eine Verdrahtung, die stumm nichts tut und dem Benutzer keinen
      Weg lässt zu sehen, warum; eine Ankerhöhe, die davon abhängt, wie viel Platz zufällig übrig
      war — also ein Bild, das über den Typ lügt; und eine Reihenfolge-Abhängigkeit, in der
      dasselbe Programm je nach Bauweise verdrahtbar oder nicht ist, was §6 (Kanonizität) direkt
      widerspricht.
      Im Code ist das `Widening::Allowed` und damit kein Sonderfall: alle drei gehen durch
      `resettle()`, wie das Anlegen eines Knotens auch.

---

## 2. ~~Zyklen werden gemeldet, nicht verhindert~~ — erledigt

**Erledigt am 2026-11-15.** `LayoutGraph::plus_edge` verweigert die Kante, die einen Zyklus
schliessen würde, auch über Hierarchieebenen hinweg, und `connection_offered` bietet ein solches
Ziel gar nicht erst an. E6 und der `visiting`-Guard bleiben als Netz unter einem Fehler an dieser
Tür, und ihre Kommentare sagen das. Kap. 4 hatte keine Begründung, die falsch herum stand — es
erwähnte den Guard gar nicht. Stattdessen sagt das `plus_edge`-Bullet in 4.3 jetzt, dass die Tür
verweigert, womit §3.3s *by construction* einen Beleg in Kap. 4 hat.

Kap. 3.1.3 führt *no cycles* unter den **strukturellen Invarianten** und sagt: *„The graph stays
valid at all times, including while it is being edited."* Eine strukturelle Invariante ist etwas,
das der Editor durchhält, nicht etwas, das ein Linter anschliessend feststellt.

*Befund, Stand vor dem Fix:*

- `LayoutGraph::plus_edge` (heute `src/layout.rs:2211`) prüft **nur** die Ein-Kante-pro-Eingang-Regel
  plus ein `debug_assert!` auf die Kantenrichtung. Ein Zyklus ist verdrahtbar.
- Abgefangen wird er dreimal *danach*: `infer::anchor_type_guarded` (heute `src/infer.rs:718`) gibt mit
  einem `visiting`-Set `Pending` zurück, `lint::cyclic_nodes` (heute `src/lint.rs:608`) meldet E6, und
  der Evaluator hat **gar kein** solches Set und würde rekursieren, bis der Stack weg ist — der
  Kommentar nennt E6 deshalb *„the one diagnostic that prevents a crash rather than a confusion."*

### Zu tun

- [x] Erreichbarkeitsprüfung in `plus_edge`: führt `from` über bestehende Kanten (über
      Volumengrenzen hinweg, auf dem geflatteten Graphen) auf `to` zurück, wird die Kante nicht
      gezogen. Dieselbe Tür, an der schon die Ein-Kante-Regel steht.
      → `LayoutGraph::plus_edge` gibt `Option` zurück, Prüfung ist `ExprGraph::closes_cycle`.
      `connection_offered` fragt dasselbe, damit ein solches Ziel gar nicht erst angeboten wird.
      Abhängigkeit heisst dabei `ExprGraph::producers_of`: Input-Kanten **plus** Match → Zweig-`Output`
      und `BranchInput` → Erzeuger am Match-Input. Ohne die beiden war ein Zyklus über eine
      Hierarchieebene (Match → aussen → Tunnel im eigenen Zweig → Zweig-`Output` → Match)
      verdrahtbar und wurde auch von E6 nicht gesehen.
- [x] `E6` bleibt trotzdem stehen — als Netz gegen einen Fehler im Editor, nicht gegen die Sprache.
      Der `visiting`-Guard in `infer.rs` ebenso. E6 läuft jetzt über `producers_of` und sieht damit
      auch den Zyklus über Ebenen hinweg.
- [x] Danach ist die Begründung in Kap. 4 die richtige herum: der Guard sichert gegen einen
      Implementierungsfehler, nicht gegen den Entwurf.
      → Gegenstandslos: Kap. 4 erwähnte weder E6 noch den Guard. Nachgezogen ist stattdessen das
      `plus_edge`-Bullet in 4.3 (`04-implementation.tex`), das bis dahin nur *„writes a single
      pair"* sagte und jetzt auch die Verweigerung nennt — Zyklus (hier) und Rückwärtskante (§3).

**[!] Zeilennummern korrigiert am 2026-10-12** — vorher 2031 / 719 / 582, alle drei veraltet.
Beim §3.3-Durchgang derselben Woche ist der Punkt noch einmal bestätigt worden, und zwar von der
anderen Seite: §3.3 sagt *„Every evaluation reaches an end **by construction**: the graph is finite
and acyclic"*, und dieses *by construction* trägt nur, solange der Editor die Invariante durchhält.
Damals war die Terminierung durch eine **Prüfung** gesichert (E6 plus `blocking()`), nicht durch
Konstruktion. Der Satz in der Arbeit bleibt stehen, dieser Punkt zieht nach — dieselbe Richtung
wie bei §11. **Seit dem Fix stimmt er:** die Tür hält die Invariante, E6 ist nur noch das Netz.

---

## 3. ~~Die Z-Monotonie der Anordnung wird nicht erzwungen~~ — erledigt

Kap. 3.2.1: *„A node lies at a higher Z than every node whose result it consumes, directly or
indirectly."* Das steht dort als Regel, die ein Layout **erfüllen muss**.

Der **Kantenkurs** ist monoton — `EdgeCurve::from_endpoints` (`src/edge.rs:66`) klemmt die
Griff-Länge auf `l ≤ |dz|`, mit Beweis im Kommentar. Die **Knotenanordnung** ist es nicht: nichts
hindert daran, einen Konsumenten vor seinen Erzeuger zu ziehen. Die Kante läuft dann zwar immer
noch monoton, aber rückwärts, und das Bild behauptet eine Auswertungsreihenfolge, die es nicht gibt.

### Zu tun

- [x] Entscheiden, **wo** die Regel greift, und dann nur dort:
      (a) beim Verdrahten — eine Kante, die gegen den Fluss liefe, wird nicht gezogen; oder
      (b) beim Verschieben — ein Zug, der einen Knoten hinter einen seiner Erzeuger brächte,
      wird verweigert; oder (c) beides.
      Vermutlich beides, mit derselben Prüfung an zwei Türen — es ist dieselbe Frage.
      → (c). Die Prüfung ist `LayoutGraph::edge_runs_forward`: der Input-Anker des Konsumenten
      steht in globalen Koordinaten auf strikt grösserem Z als der Output-Anker des Erzeugers —
      auf Ankern und nicht auf `pos`, weil ein Knoten über mehrere Zellen reicht. Verdrahten:
      `plus_edge` gibt `None`, `connection_offered` bietet das Ziel gar nicht erst an.
      Verschieben: `GraphState::resettle_bounded` verwirft einen Shove, nach dem es eine
      rückwärts laufende Kante gibt, die es vorher nicht gab (`backward_edges`) — *nicht
      schlechter* statt *sauber*, damit eine schon vorhandene Rückwärtskante nicht jeden Shove
      blockiert, auch den, der sie reparieren würde.
- [x] **Dritte Tür:** ein Edit, der einen Knoten wachsen lässt (Name, Typ, Anker), lässt
      `settle_footprints` Eindringlinge nach +Z schieben, und das konnte einen Erzeuger
      hinter seinen Konsumenten bringen. **Erledigt am 2026-11-17**, in zwei Regeln:
      - *Verdrängungsrichtung:* ein Eindringling geht entlang der Achse, auf der sein Origin am
        weitesten vom Origin des Besitzers liegt — mit Vorzeichen verglichen, weil nur in positive
        Richtung verdrängt wird; Gleichstand Z vor X vor Y; Input und Tunnel nur X. Eine Achse,
        kein Fallback. Ersetzt die alte Wahl (*inside* → Z zuerst, sonst X zur nahen Kante, auch −X).
        Unter `Allowed` weicht der Output einem Z-Push zuerst aus (`pushed`), statt ihn zu blocken.
      - *Konsumenten mitschieben:* `Flow::Kept` lässt nach jedem Eindringlings-Pass
        `restore_flow` laufen, das jeden Konsumenten genau so weit nach +Z schiebt, dass seine
        Kante wieder vorwärts läuft — transitiv, weil ein geschobener Konsument selbst Erzeuger
        ist; für einen Tunnel geht der Match zurück, dem der Branch gehört. Beide Passes
        wechseln sich ab, bis nichts mehr wandert. Jedes Edit, das Platz verlangt (`resettle`),
        hält den Fluss so; Test `settle_keeps_edges_forward`.

      Nebenbei: `harmonize_match_outputs` läuft jetzt *vor* dem Eindringlings-Pass, damit ein
      flacher Arm schon so tief gemessen wird, wie er gezeichnet wird.
- [x] **Tür (b) mit zwei Modi.** Der normale Shove bleibt bei `Flow::Unkept` und wird verweigert,
      wenn er eine Kante rückwärts drehen würde. Dieselbe Taste ein zweites Mal direkt danach
      erzwingt ihn: Settle mit `Flow::Kept`, die Konsumenten gehen mit (`ArmedShove`,
      `Refusal::Flow`). Jede andere Taste lässt die Vormerkung fallen (`disarm_shove`). Auch
      erzwungen bleibt er an das Volumen gebunden.
- [x] Zusammen mit (1) denken: beide sind Verweigerungen an der Tür, und beide brauchen dieselbe
      Antwort darauf, wie eine stille Verweigerung dem Benutzer mitgeteilt wird. Heute ist eine
      verweigerte Verschiebung still (`LayoutGraph::move_node_delta`, *„Silently, because it is a
      refusal and not an anomaly"*) — das trägt, solange es selten ist, und wird fragwürdig, wenn
      es drei Regeln sind. **Stand nach §2/§3:** es sind jetzt drei (Volumen, Footprint, Z-Ordnung
      in `resettle_bounded`), weiterhin still mit `debug!`. Beim Verdrahten ist die Verweigerung
      sichtbar, weil das Ziel nicht aufleuchtet; beim Shove nicht.
      **Stand 2026-11-17:** die Z-Ordnung spricht jetzt — nach ihrer Verweigerung bietet die
      Key-Bar die zweite Taste an (`Ctrl+same again`). Volumen und Footprint sind weiterhin still.
      **Erledigt am 2026-11-28.** Alle drei sprechen jetzt: die Z-Ordnung über die Key-Bar, weil sie
      eine Taste anzubieten hat, Volumen und Footprint als **Notice** über dem Run-Panel (siehe
      unten, *Nachtrag*). Ein Erzwingen gibt es
      für die beiden neuen nicht — was an ihnen vorbeikommt, ist Platz, und den macht man in INSERT.
      Den Grund kennt nur das Layout, also gibt es ihn zurück, statt dass `main.rs` ihn aus einem
      unveränderten Layout erraten müsste: `layout::Blocked { Volume, Room }`.
      `move_node_delta` liefert `Blocked::Volume`, wenn eine Fläche des Volumens den Zug weggenommen
      hat — Ursprung, ferne Ecke, Eingangs- und Output-Reihe in Z —, aber nicht, wenn es der Pin
      des Knotentyps war (ein Input, der seine Reihe hält, hält eine Regel seiner Art). Die beiden
      Prüfungen nach dem Settle fasst `LayoutGraph::blocked()` zusammen, `within_extent` vor
      `footprints_settled`; `Refusal::Room` ist dafür `Refusal::Blocked(_)` geworden. Ein erzwungener
      Shove, der trotzdem an der Z-Ordnung scheitert, meldet `Room`: er scheitert nur dort, wo für
      die Konsumenten kein Platz bleibt. Die `debug!`-Zeile bleibt. Tests
      `move_reports_the_volume` und `blocked_tells_the_volume_from_room`.
      **Nachtrag 2026-11-28 (der Autor): keine Key-Bar-Zeilen, sondern Notices.** Zuerst standen
      die beiden als Readout-Zeilen `blocked` · … in `BINDINGS` — aber die Key-Bar ist eine
      Tabelle von Tasten, und eine Zeile ohne Taste ist ein Satz in der falschen Form. Jetzt:
      `Notices` (Resource) und `sync_notices` zeichnen Textzeilen auf das Dach des Run-Panels, die
      neueste unten, die älteren schiebt sie hoch; jede steht 20 s und blendet in den letzten 6 s
      aus (`NOTICE_LIFETIME_SECONDS`, `NOTICE_FADE_SECONDS`), höchstens fünf auf einmal. Dieselbe
      Meldung direkt hintereinander wird gezählt (`… (×3)`) und startet ihre Uhr neu, statt den
      Stapel zu füllen. Texte: *Shove blocked at the volume edge — open room in INSERT* und
      *Shove blocked: no room — what it pushes cannot give way* (`blocked_notice`). Das Key-Panel
      rechnet die Höhe des Stapels von seinem Platz ab. `PickState::blocked`,
      `keymap::Context::blocked` und die beiden Readout-Zeilen sind wieder weg.

---

## 4. ~~Die Lücke am Anker bei Typfehlschlag fehlt~~ — erledigt

**Erledigt am 2026-11-17.** Ein Strang, den kein Fall am Eingangsanker annimmt, behält seine
Zeile und endet an der nahen Grenze der Ankerzelle (`render::input_cell_near_boundary_world`),
statt auf Zeile 0 anzudocken. Die Pending-Kante endet an derselben Grenze — Kap. 3.2.3 sagt auch
für sie *„never reaches the anchor at its far end"*. `EdgeStrand::target_row` und `admitting_row`
geben jetzt `Option<usize>` zurück: ein Strang mit Lücke landet nirgends, nur der Caret fällt beim
Springen weiter auf Zeile 0 zurück.

Kap. 3.2.3, *Connected anchors of different types*: findet ein Fall des Ausgangsankers **keinen**
Fall am Eingangsanker, dann *„the edge keeps its shape and its Y level, but stops at the near
boundary of the anchor's cell instead of reaching it, so a gap stands where a connection would be."*

*Befund, Stand vor dem Fix:*

Der Code zielt stattdessen auf Zeile 0 (damals `src/main.rs:6810`):

```rust
// No matching leaf at the target: aim at its first row.
None => 0,
```

Beim `Match` wird die Lücke gezeichnet, und der Code **nennt den Unterschied selbst**
(damals `src/main.rs:6947`): *„Note the deliberate divergence from the edge pass, which aims an unmatched
leaf at row 0: docking a `Bool` arm onto an `Integer` band would draw the lie that it consumes it.
Here the gap is the statement."* Das Argument gilt für eine gewöhnliche Kante genauso.

### Zu tun

- [x] Im Kantenlauf denselben Weg gehen wie `spawn_declared_cell_links`: kein Ziel gefunden →
      Strang bis an die *nahe* Grenze der Ankerzelle zeichnen und dort enden, statt auf Zeile 0
      anzudocken.
- [x] Dabei auf den Unterschied achten, den 3.2.3 macht: die Lücke ist ein **Typfehler** (durchgezogen,
      mit Lücke), das gestrichelte Band ist **`pending`** (noch nichts bekannt). Beide zeigen eine
      Lücke, die Strichelung trägt, welcher Fall es ist.
      → Nicht *derselbe* Weg wie `spawn_declared_cell_links`: ein Match-Arm, der eine Zeile nicht
      nimmt, bekommt gar keinen Strang, weil er nie mit ihr verbunden war. Eine Kante ist
      verdrahtet, also wird ihr Strang gezeichnet und endet vor der Zelle. Der Doc-Kommentar dort
      sagt das jetzt.

---

## 5. ~~Der Subtyp-Übergang wird als Zeilenwechsel gezeichnet, nicht als Verbreiterung~~ — erledigt

Kap. 3.2.3: *„Where a literal type meets its base type, the thin line broadens into the full band
over the course of the edge, and several literal types can merge into the same band."*

Eine gewöhnliche Kante wird mit **konstanter** Höhe und konstantem Linienmodus gebaut
(`src/main.rs:6828`, `height_start == height_end`, `line_mode_start == line_mode_end`). Das
Zusammenführen entsteht nur dadurch, dass mehrere Stränge auf **derselben Zielzeile** landen
(gefunden über `infer::subsumes`). Echtes Verjüngen und Öffnen gibt es ausschliesslich auf den
Struktur-Verbindungen von `Match` und `TypeCast`.

Der Shader kann es bereits — `edge_band.wgsl` rampt die Breite in Weltmassen über die Bogenlänge,
und `build_tapered_ribbon_mesh` baut die passende Geometrie. Es wird im Kantenlauf nur nicht benutzt.

### Zu tun

- [x] Im Kantenlauf `build_tapered_ribbon_mesh` benutzen, wenn Quellzeile und Zielzeile
      unterschiedliche Formen haben (Linie → Band), und `line_mode_start`/`line_mode_end`
      entsprechend besetzen.
      → **Erledigt am 2026-11-28.** `spawn_edge_strands` baut jeden Strang jetzt aus zwei
      `whole_row_end`s und `build_tapered_ribbon_mesh`, wie die Struktur-Verbindungen.
      Welche Form jedes Ende hat, entscheidet `render::strand_ends_as_line`: beide Enden fragen
      `leaf_is_drawn_as_line` von *ihrer* Zeile — die Quelle mit `anchor_literal`, das Ziel mit
      dem neuen `render::input_anchor_value`, über das jetzt auch die fünf Eingangsanker in
      `layoutnode_to_rendernode` gezeichnet werden, damit Strang und Zeile dieselbe Antwort
      lesen. Ein Strang mit Lücke behält seine Form. `edge::build_ribbon_mesh` ist weg, es hatte
      keinen Aufrufer mehr. Gleich geformte Kanten sehen aus wie vorher.
      Band → Linie kann bei einer verdrahteten Kante nicht vorkommen (ein Basistyp landet nur auf
      einer Basistyp-Zeile, und die zeigt einen Wert nur, wenn ihre Quelle einen schickt — dann
      wäre schon der Strang eine Linie). Nur ein Draft auf einen Eingang, den noch etwas anderes
      speist, kann es; er wird gleich behandelt und verjüngt sich auf die Linie, die dort steht.
- [x] Prüfen, was das für den Fall *mehrere Literale in dasselbe Band* heisst: laufen dann zwei
      sich öffnende Stränge übereinander? Falls ja, ist entweder die Regel in 3.2.3 gemeint als
      „sie treffen sich am Band und öffnen gemeinsam", oder sie braucht dort einen Halbsatz.
      **Erst am Bild entscheiden, dann schreiben.**
      → Entschieden: **jeder Strang öffnet selbst, am Ziel deckungsgleich.** Laufen `3` und `5`
      in dasselbe `Integer`-Band, verbreitert sich jede Kante für sich, und am Ziel liegen beide
      als volles Band übereinander; es gibt kein gemeinsames Stück. Gezeichnet ist es so, aber
      noch nicht angeschaut — **am Bild beurteilen** (z. B. ein Match mit `1|2`-Ausgang in einen
      `Integer`-Parameter oder in einen Tunnel). Achten auf: Flackern, wo die beiden Bänder
      deckungsgleich sind und nur eines vom Hop weiss gemalt wird; und bei ausgeblendeten
      Scopes (`opacity < 1`, geblendet), ob die Überlagerung dichter wirkt als ein Band. Danach
      den Halbsatz in 3.2.3 schreiben.
      → **Erledigt am 2026-11-29** (vom Autor bestätigt).

---

## 6. ~~[!] Das Layout ist möglicherweise nicht kanonisch~~ — erledigt

  **Erledigt am 2026-11-15.** `multi_cell_owners` (`src/layout.rs:1671`) gibt die Besitzer nach
  Id sortiert zurück, `match_ids` wird vor dem `fold` sortiert (`:1844`), und `footprint_intruder`
  (`:1727`) wählt per `min_by` über `(pos.x, pos.y, pos.z, id)` statt per `find_map` über die Map.
  Das ist die Ordnung von `hop_candidates`; die Liste zu sammeln und zu sortieren war nicht nötig,
  gebraucht wird nur der erste. Jede der drei Stellen begründet es im Kommentar.

  **Eine vierte Stelle stand nicht in der Liste: `occupancy_map` (`:837`).** Sie fügt erst alle
  Matches, dann alle anderen ein, und wo zwei Nicht-Matches eine Zelle teilen, gewann der in der
  Hash-Reihenfolge spätere. Das ist kein Picking-Detail: `move_node_delta` liest daraus den
  Swap-Partner und `jump_delta` das Überspringen eines Match-Stapels, und jeder Push von
  `settle_footprints` geht durch `move_node_delta`. Geteilte Zellen bleiben in einem gesettelten
  Layout legal stehen: ein Knoten, der nur hineinreicht, und `BranchInput`/`Output`, die
  `footprint_intruder` überspringt. Jetzt entscheidet eine Regel: ein Nicht-Match schlägt einen
  Match (wie bisher, damit das Pattern seine Zeile hält), wer auf der Zelle *steht*, schlägt den,
  der nur hineinreicht, und sonst die kleinere Id.

  **Die Gegenprobe ist ein Test**, der erste im Crate: `layout::tests::settle_does_not_depend_on_hash_order`
  (`:3515`) baut ein absichtlich überfülltes Programm (ein `+`-Call, ein Match, sechs Konstanten
  übereinander), prüft, dass es mit Eindringlingen startet, und settelt es 33-mal aus frischen
  Maps: jede bekommt ihr eigenes `RandomState`, also ihre eigene Iterationsreihenfolge. Verglichen
  wird `(Scope-Pfad, node::Id, IVec3)` sortiert, über alle `sub_layouts`. **Gegen den alten Code
  schlägt er fehl, und zwar schon im ersten Lauf**: die Konstanten `Id(9)`–`Id(11)` landen auf
  `(2,0,2)`/`(4,0,2)`/`(3,0,1)` gegen `(3,0,2)`/`(2,0,2)`/`(4,0,1)`. Das „im Prinzip“ unten war
  also eine Untertreibung: das Layout hing tatsächlich an der Hash-Reihenfolge.

  Offen und abgetrennt: `node_at` hat dieselbe Form, betrifft aber nur das Picking (§22).

Trifft eine Behauptung der Arbeit, nicht nur ein Bild: 3.2.2 sagt *„The same expression therefore
always has the same semantic structure"*, und die Versionskontroll-Geschichte in Kap. 6 hängt daran,
dass zwei visuell identische Programme nicht in der Datei differieren können.

`settle_footprints` (`src/layout.rs:1601`) iteriert `layout_nodes.keys()` **unsortiert** —
für `match_ids` (`:1615`), für `owner_ids` (`:1623`) — und wählt den Eindringling per `find_map`
über dieselbe ungeordnete Map (`:1662`). Jeder Besitzer verändert das gemeinsame Layout, und ein
späterer kann einen früheren erneut stören. Das Ergebnis kann damit im Prinzip von der
Hash-Iterationsreihenfolge abhängen.

Dass es ein Versehen ist und keine Haltung, zeigt der Kontrast: `lint.rs` sortiert seine Ids,
`source_order` sortiert samt Id-Tiebreak, `hop_candidates`, `reachable_anchors`
und `create_candidates` sortieren ebenfalls — und jede dieser Stellen begründet es im Kommentar.

### Zu tun

- [x] `match_ids` und `owner_ids` sortieren (nach `node::Id`, das ist bereits `Ord`).
- [x] Die Eindringling-Auswahl deterministisch machen: statt `find_map` über die Map die
      Kandidaten sammeln, nach Adresse und Id sortieren und den ersten nehmen — dieselbe Form,
      die `hop_candidates` schon hat. Gemacht als `min_by`, siehe oben.
- [x] `occupancy_map` eine Regel für geteilte Zellen geben. Kam beim Umsetzen dazu, siehe oben.
- [x] Danach eine Gegenprobe: dasselbe Programm zweimal aus demselben Ablauf bauen und die
      Positionen vergleichen. Solange es keine Serialisierung gibt, reicht ein `Vec` der
      `(node::Id, IVec3)` sortiert und verglichen. Ist der Test oben, gegen den alten Code rot.

  **Nachtrag 2026-10-12: die Arbeit behauptet die Ordnung nicht mehr.** §4.3 ¶*Step 2* schrieb
  *„Then, **from the origin cell outwards**, overlapping footprints are settled"* und hat damit
  eine Determiniertheit behauptet, die `settle_footprints` nicht hat (`layout.rs:1663` und
  `:1816` iterieren unsortierte `HashMap`-Keys). Die Wendung ist gestrichen; der Rest des Satzes
  war wahr und steht. **Damit ist dieser Punkt kein Textwiderspruch mehr, sondern nur noch ein
  Determiniertheitsrisiko** — und die beruhigende Hälfte gilt weiter: `canonical` kommt im ganzen
  Manuskript nicht vor, also fälscht die Hash-Reihenfolge keinen gedruckten Satz. §3.2.2 darf
  keinen bekommen.

---

## 7. ~~[!] `LayoutNode::pos` ist `Vec3`, sollte aber eine Zelladresse sein~~ — erledigt

Aufgefallen am 23.09.\ beim Zeichnen der Datenstruktur für Abbildung 4.2: der Autor ging davon aus,
dass die Position ganzzahlig ist. Sie war es nicht.

**Erledigt am 26.09.** Der Befund, wie er stand:

```rust
// src/layout.rs, vor dem 26.09.
pub struct LayoutNode {
    pub node_id: crate::model::node::Id,
    pub pos: Vec3,          // <- f32 x 3
    pub shape: NodeShape,   // <- Vec<(IVec3, CellRole)>, also ganzzahlig
    pub gap_above: i32,
}
```

`pos` ist jetzt `IVec3`, und `gap_above` bleibt genau da, wo es ist: eine Arm-Zeile wird von
`respace_match_patterns` *abgeleitet* (erste Zeile fest, dann je Arm `+ gap_above`
`+ branch_row_height`), also ist `pos.y` eines Patterns eine Antwort. Den erklärten Weissraum aus
dem Abstand zweier Zeilen zurückzulesen hiesse, die Frage aus der Antwort zu stellen — und ein
Zweig, der in die Lücke wächst, frisst sie dann auf und gibt sie beim Schrumpfen nicht zurück.

**Der Widerspruch steht im selben `struct`:** `shape` adressiert Zellen mit `IVec3`, `pos` mit
`Vec3`. Jede Stelle, die aus `pos` eine Adresse braucht, rundet — `ln.pos.round().as_ivec3()`
kommt im Layout und in `main.rs` mehrfach vor.

**Warum das mehr als Kosmetik ist.** 3.2.2 sagt, jede Koordinate sei ein nicht-negativer
*ganzzahliger* Wert und eine Zelle habe eine *Adresse*. Eine Fliesskommazahl ist keine Adresse:
sie kann zwei Werte haben, die auf dieselbe Zelle runden, und sie macht Gleichheit und damit auch
die Kanonizität des Layouts (§6) wackliger, als sie sein müsste.

**Kein Grund dagegen gefunden:** die Animation läuft über `Transform` der Bevy-Entities
(`animate_nodes`, `src/main.rs:6054`) und nicht über `pos`, also braucht die Zwischenwerte niemand.

### Zu tun

- [x] `pos: Vec3` → `pos: IVec3`, und die `round().as_ivec3()`-Aufrufe entfallen lassen.
      Erledigt am 26.09. Mitgegangen sind vier Toleranzvergleiche (`< 0.5` zweimal, `+ 0.001`,
      `length_squared() < 0.25`), das `total_cmp` in `source_order` — auf `i32` gibt es kein NaN,
      die Ordnung ist total, weil der Typ es ist —, `PATTERN_LOCAL_Z: f32` → `i32` und
      `Axis::unit`. `render::cell_center_world` nimmt jetzt eine `IVec3`: das ist der eine Ort, an
      dem aus einer Adresse ein Punkt wird, und fünf Aufrufstellen in `main.rs` haben dafür ihr
      `.as_vec3()` verloren. `LayoutAnchor::pos` ist weg — es war immer `Vec3::splat(1.0)` und
      wurde nirgends gelesen, also gerade keine Adresse.
- [x] Dabei prüfen, ob irgendwo eine Zwischenposition gebraucht wird: **nein.** Positionen werden
      ausschliesslich in `src/layout.rs` geschrieben, und `animate_nodes` (`src/main.rs`) ist
      auskommentiert. Die einzigen echten Halbzahlen sind Zell- und Volumen-Mittelpunkte, und die
      entstehen beide erst in der Darstellung (`cell_center_world`, `spawn_volume_surfaces`).
- [x] Zusammen mit §6 erledigen: ganzzahlige Positionen sind die halbe Miete für ein vergleichbares,
      kanonisches Layout. Die Gegenprobe ist jetzt billig — ein `Vec<(node::Id, IVec3)>` sortiert
      und verglichen —, aber §6 selbst (die ungeordnete Iteration in `settle_footprints`) steht noch.
      Erledigt am 2026-11-15 mit §6; die Gegenprobe vergleicht genau dieses `Vec`, um den
      Scope-Pfad erweitert.
- [x] Danach `figures/implementation-datamodel.tex` nachziehen — dort steht `pos & Vec3` und
      `reserved_max & IVec2`, beides jetzt falsch, und ein `[!]`-Block zeigt auf diesen Punkt.
      Nicht bloss zwei Wörter: die Kommentare in der Abbildung rechnen Geometrie an der Breite der
      Zelle `reserved_max`+`IVec2` vor, und `extent`+`IVec3` ist schmaler.
      Am 2026-11-15 nachgesehen: **war schon nachgezogen.** Die Abbildung druckt `extent & IVec3`
      und `pos & IVec3`, und ihre `[!]`-Blöcke vom 26.09. sagen es samt neu gerechneter Geometrie.

---

## 8. Kleinkram, aufgelaufen beim Gegenlesen

- [x] `EType::SumType` vergleicht in `types_match` (`src/infer.rs:1231`) **paarweise in
      Reihenfolge**, also sind `Integer|None` und `None|Integer` nicht gleich. In der Praxis
      baut nur `or_none` und `normalize_leaves` Summen, also ist die Ordnung faktisch kanonisch —
      aber es ist eine Falle, die beim nächsten Aufrufer zuschnappt.
      → Erledigt am 2026-11-28: `types_match` paart die Glieder jetzt eins zu eins in beliebiger
      Reihenfolge (Multimenge). Test: `infer::tests::sum_types_match_in_any_order`.
- [ ] `FunctionDeclarationId` ist der Zeilenindex im Katalog (`src/model/function_declaration.rs:31`),
      also nur unter Anhängen stabil. Wird irgendwann serialisiert, muss es ein Name sein.
- [x] **Das `E`-Präfix ist keine Konvention, sondern eine Familie — entscheiden, ob das so
      bleiben soll.** Gezählt am 2026-09-23: von 31 Enums tragen **fünf** ein `E`-Präfix —
      `ENode` (`src/model/node.rs:21`), `EAnchor` (`src/model/anchor.rs:20`), `EType`
      **zweimal** (`src/model/type.rs:11` und `src/infer.rs:14`) und `EValue`
      (`src/eval.rs:20`). Alle fünf benennen ein Ding der **Sprache**. Die übrigen 26 tragen
      keines: `CellRole`, `CastKind`, `Severity`, `CameraMode`, `Axis`, `PickKind` und so fort.
      (`EditorMode`, `EditTarget`, `EvalPhase` beginnen zwar mit `E`, aber als Wort — *Editor*,
      *Edit*, *Eval* —, nicht als Präfix.)
      **Gelesen als „Enums heissen `E…`" ist der Code an 26 von 31 Stellen falsch; gelesen als
      „Typen der Sprache heissen `E…`" ist er vollständig konsistent.** Die zweite Lesart ist
      die wahrscheinliche und die nützlichere, weil sie eine Schicht markiert statt einer
      Sprachkonstruktion. Unter ihr wäre `ECellRole` **falsch**: eine Zellenrolle ist ein Ding
      des Layouts, kein Ding der Sprache.
      Aufgekommen beim Zeichnen von Abbildung 4.2 der Arbeit
      (`../bsc-thesis/figures/implementation-datamodel.tex`), die deshalb `CellRole` schreibt.
      Wird anders entschieden, sind beide Stellen zu ändern.
      **Der eine Punkt, der unabhängig von der Entscheidung stört:** `EType` gibt es zweimal,
      in `model::r#type` und in `infer`, mit verschiedenen Varianten und einer Einbahn-Brücke
      (`infer::graph_type_to_eval_type`). Zwei gleichnamige Typen in einem Crate sind eine
      Falle, ganz gleich wie das Präfix ausgeht.
      → **Entschieden am 2026-11-28 (der Autor): der Namespace ist die Doku.** Das `E` bleibt die
      Familie „Typen der Sprache“, `CellRole` bleibt ohne. Beide `EType` behalten ihren Namen,
      weil der Pfad sie trennt — `model::r#type::EType` ist, was ein Knoten **deklariert**,
      `infer::EType` das Vokabular der Typregeln (dazu Summe und `Pending`), in dem Signaturen,
      Werte und Stränge sprechen. Damit das trägt, darf keiner von beiden importiert werden:
      - `src/edge.rs` hatte die einzigen zwei Nicht-Bevy-Imports (`use crate::infer::EType`,
        `use ab_glyph::{…}`) — beide gestrichen, alles voll qualifiziert, die `ab_glyph`-Traits
        in UFCS (`ab_glyph::Font::as_scaled(font, …)`).
      - Was dem Namespace widersprach, war die Brücke: `graph_type_to_eval_type` nannte einen
        dritten Typ („eval type“), den es nicht gibt — der Evaluator hat `EValue`. Heisst jetzt
        `infer::from_model_type`; die `eval_type`-Locals in `render.rs` heissen `etype`.
      - Der Doc-Kommentar von `infer::EType` sagt jetzt, warum es zwei gibt und wie man sie
        auseinanderhält.
- [x] Die drei harten Schleifendeckel (`0..128` in `settle_footprints` und in `move_node_delta`,
      `MAX_WALK_STEPS` beim Strahl) stehen begründet da und bleiben. Nachgesehen am 26.09., nachdem
      §1 das Volumen zu einer echten Schranke gemacht hat: der Deckel in `settle_footprints` ist
      **weiterhin erreichbar**, aber seltener, weil eine verweigerte Verschiebung jetzt früher
      abbricht — die Schleife liest die unveränderte Position und bricht ab, statt zu pollen. Neu
      ist, dass ein nicht konvergierter Lauf nicht mehr stillschweigend durchgeht: unter
      `Widening::Refused` prüft `footprints_settled()` genau das und verwirft den Edit.
      **Was offen bleibt:** unter `Widening::Allowed` wird nicht geprüft. Ein Edit, der um Platz
      bittet, bekommt ihn, also hat die Kaskade dort immer ein Ziel — bis auf den Deckel selbst.
      Falls der je zuschlägt, steht das Layout mit einer Überlappung da, so wie vorher auch.

---

## 9. ~~`TermGraph` → `ExprGraph` umbenennen~~ — erledigt im Prototyp

**Erledigt am 2026-11-15.** `struct ExprGraph` in `src/model/expr_graph.rs`, kein `TermGraph` und
kein `term_graph` mehr in `src/`. Offen ist nur noch der Nachzug in `../bsc-thesis` (letzter
Punkt unten).

**Entschieden am 2026-10-04, auf CPs `\cp{rename?}` in Abschnitt 4.2 der Arbeit. Die Arbeit und
ihre drei Abbildungen sind bereits umbenannt, der Prototyp zieht nach** — also ist dies die eine
Stelle, an der Arbeit und Code heute bewusst auseinanderlaufen. Vermerkt ist das auch im Kopf von
`../bsc-thesis/figures/implementation-datamodel.tex`, in der Liste der Namen, die vom Code
abweichen; nach dieser Umbenennung fällt dort eine Zeile weg.

**Warum nicht `TermGraph`:** *term graph* ist Vokabular des Term-Rewriting. Die Arbeit führt es
ausdrücklich nicht — sie sagt durchgehend *DAG* oder *graph* — und CP müsste es gelehrt bekommen,
um den Kasten in der Abbildung lesen zu können.

**Warum `ExprGraph` und nicht `ExprDag`:**

- `LayoutGraph` und `ExprGraph` sind das Paar, das der Lead von 4.2 als *die zwei Strukturen*
  benennt: die eine trägt die Berechnung, die andere die Position jedes Knotens. Mit `Dag` auf
  der einen und `Graph` auf der anderen Seite liest sich das Paar nicht als Paar.
- `Graph` ist in diesem Crate schon das Kopfwort für diese Art Ding: `LayoutGraph`,
  `GraphState`, `WalkedGraph`.
- **`Dag` würde eine Invariante behaupten, die der Typ nicht hält.** `LayoutGraph::plus_edge`
  (`src/layout.rs:2031`) prüft nur die Ein-Kante-pro-Eingang-Regel, ein Zyklus ist verdrahtbar
  (§2). Solange §2 offen ist, ist `Graph` die ehrliche Benennung.
  **Nach §2 (2026-11-15) gilt das weiter:** die Azyklizität hält jetzt der Editor an der Tür
  (`LayoutGraph::plus_edge`), nicht der Typ — `ExprGraph::plus_edge` prüft nichts, und
  `incoming_edge` ist `pub`. Ein `ExprDag` würde also immer noch mehr behaupten, als er hält.
- `ExprDAG` in Grossbuchstaben wäre ohnehin falsch geschrieben: `clippy::upper_case_acronyms`
  (Gruppe `style`, warn by default) greift bei drei Grossbuchstaben in Folge. Zu prüfen ist
  dabei, ob die style-Lints hier überhaupt laufen — `struct AABB` (`src/layout.rs:391`) steht
  ohne `allow` da und müsste denselben Lint auslösen.

### Zu tun

- [x] `struct TermGraph` → `ExprGraph`. Gezählt am 2026-10-04: **57 Vorkommen `TermGraph`** in
      `src/model/term_graph.rs` (4), `src/infer.rs` (16), `src/layout.rs` (16), `src/lint.rs` (8),
      `src/main.rs` (8), `src/eval.rs` (4), `src/render.rs` (1).
- [x] `term_graph` → `expr_graph`, **48 Vorkommen**: `src/infer.rs` (16), `src/layout.rs` (10),
      `src/lint.rs` (8), `src/main.rs` (8), `src/eval.rs` (4), `src/render.rs` (1),
      `src/model.rs` (1, die `mod`-Deklaration).
- [x] Datei `src/model/term_graph.rs` → `src/model/expr_graph.rs`, und `mod term_graph;` in
      `src/model.rs` mit.
- [x] Der Doc-Kommentar in dieser Datei begründet, warum `incoming_edge` am **ankommenden** Ende
      gekeyt ist. Diese Begründung steht jetzt auch in 4.2 der Arbeit — bleibt beides stehen,
      aber wer eines ändert, ändert das andere mit.
- [ ] Danach gegenprüfen, dass in `../bsc-thesis` kein `TermGraph` mehr steht: heute ist noch
      **eine** Stelle übrig, der Pfad `model/term_graph.rs` in einem Kommentar von
      `figures/implementation-datamodel.tex`. Der ist richtig, solange die Datei so heisst.
      **Stand 2026-11-15, noch offen:** die Datei heisst jetzt `expr_graph.rs`, also sind in
      `figures/implementation-datamodel.tex` zwei Kommentarstellen zu ändern — Z. 135 der Pfad
      → `model/expr_graph.rs`, und in der Abweichungsliste Z. 87–97 der Eintrag
      `ExprGraph -> TermGraph` raus, Z. 85 `SECHS NAMEN` → `FUENF NAMEN`.
- [x] Zusammenhang mit §8: die Entscheidung über das `E`-Präfix betrifft `ExprGraph` **nicht** —
      das Präfix sitzt auf Enums, die ein Ding der Sprache benennen, und dies ist ein `struct`
      des Modells. Kein `EExprGraph`.

  **Nachtrag 2026-10-12: Kapitel 4 ist fertig und nennt `ExprGraph` jetzt an acht Stellen**,
  Appendix B schickt den Leser ins Repository, und `fig:implementation-datamodel` druckt
  `struct ExprGraph` als Kastentitel. Die befristete Abweichung ist damit so sichtbar wie sie
  werden kann: **wer dem Verweis folgt, findet den Namen nicht, den das Kapitel acht Mal nennt.**
  Dieser Punkt sollte vor der Abgabe laufen, und er ist reines Umbenennen (57 × `TermGraph`,
  48 × `term_graph`), also risikolos.




## 10. ~~Kein Hotkey fürs Auswerten~~ — erledigt im Prototyp, offen in der Arbeit

  **Erledigt am 2026-11-26, und grösser als geplant: EVALUATE ist ein dritter Modus** neben NORMAL
  und INSERT (Entscheidung des Autors). EVALUATE ist NORMAL ohne die Edits: der Caret läuft weiter
  mit `hjkl`, Pfeilen und `Alt`-Sprüngen, `i`, `Delete`, Verschieben und Kante-Ziehen fallen weg.
  Damit wird `Ctrl` frei, und dieselbe Taste, die in NORMAL einen Knoten im Raum verschiebt,
  verschiebt in EVALUATE den Lauf in der Zeit.

  | Taste | Wo | Was | Knopf |
  |---|---|---|---|
  | `e` | NORMAL | Lauf beginnen, Schritt für Schritt | ▶ (leer) |
  | `Shift+e` | NORMAL | Lauf beginnen, bis zum Ende | ▶▌ |
  | `Ctrl+l` / `Ctrl+h` | EVALUATE | Schritt vor / zurück, gehalten wiederholt | ▶ / ◀ |
  | `Ctrl+Shift+l` | EVALUATE | bis zum Ende | ▶▌ |
  | `Ctrl+Shift+h` | EVALUATE | zurück auf Schritt 0 (Verlauf bleibt) | — |
  | `Escape` | EVALUATE | Lauf beenden, zurück nach NORMAL | ■ |

  - **Der Modus ist abgeleitet, nicht gespeichert:** `mode_now` meldet EVALUATE, solange
    `EvalPhase::Running` steht; die Resource `EditorMode` hält nie `Evaluate`. Ein gespeicherter
    Modus hätte an jedem der rund zehn Übergänge der Phase mitgeschrieben werden müssen.
  - Die Modus-Anzeige hat drei Segmente, EVALUATE in der Farbe der Werte (`VALUE_LABEL_COLOR`).
    INSERT ist im Lauf nicht anwählbar, wie `i`. Ein Lauf aus INSERT verlässt INSERT zuerst
    (`yield_insert_to_run`).
  - Werte-Modal: erstes Feld fokussiert, `Tab`/`Shift+Tab`, `Return` wertet aus, `Escape` bricht
    ab. Fehler-Modal: `Return`/`Escape`. **Nicht** in `BINDINGS`, siehe §24.
  - Ein Start, den Fehler verweigern, lässt die Fehlerliste dreimal blinken — nur von der
    Tastatur aus (`DiagnosticsAlarm`); beim Knopf sitzt die Hand direkt unter der Liste.
  - `Tab` ist in EVALUATE aus: das Editor-Panel ist im Lauf verborgen und bleibt es.

  **Gefunden am 2026-09-29** beim Extrahieren der echten Bindings für den README, und es ist die
  einzige Abweichung in dieser Liste, die eine **Behauptung der Arbeit** verletzt und nicht ein Bild.
  §3.2.5 *Keyboard-centric* sagt: *„Programming in SemGrid is optimized for and fully covered by
  keyboard inputs; mouse input is optional."* Ein Lauf wird im Prototyp aber ausschliesslich über
  Bildschirmknöpfe gestartet und gesteppt (`▶`, Schritt, `■`), es gibt dafür keine Taste.

  **Seit 2026-10-09 steht die Behauptung an einer zweiten Stelle:** Kapitel 1 §1.3 ¶*Interaction*
  sagt *„Every action is reachable from the keyboard, and the mouse is optional."* Damit tragen
  Einleitung und Spezifikationskapitel dieselbe Aussage.

  **[!] KORRIGIERT AM 2026-10-19: DIE PRÄMISSE OBEN IST VERALTET, UND ZWAR IN BEIDEN ZITATEN.
  Keiner der zwei Sätze steht noch im Manuskript.** Nachgemessen beim Kapitel-3-Durchgang:

  - §3.2.5 sagt heute *„Every **movement** and every **edit** is reachable from the keyboard, and
    the complete assignment of keyboard and mouse to the actions they reach is given in the
    prototype's repository."*
  - §1.3 sagt heute *„an author navigates and edits an expression from the keyboard, and the mouse
    stays optional."*

  Einen Lauf zu starten ist weder eine Bewegung noch ein Edit. **§3.2.5 und §1.3 werden durch die
  fehlenden Tasten also nicht verletzt**, und die Einordnung oben — *„die einzige Abweichung, die
  eine Behauptung der Arbeit verletzt"* — gilt für diesen Punkt nicht mehr.

  🎯 **Was weiterhin falsch ist, sind zwei andere Sätze, und beide versprechen Vollständigkeit:**
  Anhang B sagt, der README halte *„every possible action of the editor, with the context it
  applies in"*, und §3.2.5 verspricht im selben Atemzug *„the complete assignment of keyboard and
  mouse to the actions they reach"*. Vier Auswertungsaktionen haben in `BINDINGS` keine Zeile, aus
  der sie extrahiert werden könnten — also ist **der README unvollständig und die zwei
  Vollständigkeitsversprechen sind unbelegt**. Die Aufgabe bleibt damit bestehen; nur ihre
  Begründung ist eine andere geworden.

  **Entschieden am 2026-10-09 (Autor): Tasten nachrüsten, Behauptung NICHT einschränken.** Die
  Alternative wäre gewesen, §3.2.5 und §1.3 zu relativieren — der Entwurf will aber die
  Tastaturvollständigkeit, und sie ist der Grund, aus dem der Caret überhaupt das tragende Element
  ist (Kapitel 7 stellt die Kette Gitter → Adresse → Caret als den einen Claim der Arbeit hin).

  ### Zu tun

  - [x] Tastenbindungen für die vier Aktionen des Auswertens: Lauf starten, einen Schritt vor,
        einen Schritt zurück, Lauf beenden. Die Rückwärts-Aktion ist nicht optional — §3.3.1 hält
        ausdrücklich fest, dass eine Auswertung vorwärts *und* rückwärts gegangen werden kann.
        → Es waren fünf (▶▌ fehlte in der Zählung), dazu kam `Ctrl+Shift+h`. Tabelle oben.
  - [x] Die Bindings in `BINDINGS` (`src/keymap.rs`) eintragen und nicht daneben, denn die
        Tastentabelle des README ist daraus extrahiert — sonst stimmt der README still nicht mehr.
        → `Group::Run`, Prädikate `looking`, `evaluating`, `paneled`, `pointing_wiring`.
  - [x] README neu erzeugen. Anhang B der Arbeit sagt, der README enthalte *„every possible action
        of the editor, with the context it applies in"*; ohne die Auswertungstasten ist das falsch.
        → Abschnitt „Evaluation" mit Tabelle, dazu die Modal-Tasten als eigene, handgeschriebene
        Tabelle (sie stehen nicht in `BINDINGS`, §24).
  - [x] Die Bildschirmknöpfe bleiben. Die Arbeit verlangt Tastaturvollständigkeit, nicht
        Mausfreiheit — §3.2.5 führt Tastatur und Maus ausdrücklich als Redundanz auf der
        *Eingabeseite*.
  - [ ] **In der Arbeit nachziehen: EVALUATE als dritter Modus.** Überall, wo von zwei Modi die
        Rede ist (mindestens §3.2.5 und die Modus-Beschreibung), auf drei bringen; §3.3.1
        (vorwärts *und* rückwärts) an EVALUATE und `Ctrl+h`/`Ctrl+l` binden; das Argument „`Ctrl`
        heisst handeln statt bewegen — im Raum in NORMAL, in der Zeit in EVALUATE" ist ein Satz
        wert. Anhang B folgt aus dem README. Erst Stellen suchen und Wortlaut vorschlagen.
  - [ ] Danach ist `CLAUDE.md` Punkt 18 in `../bsc-thesis` erledigt und kann gestrichen werden.

---

## 11. ~~Ein Typfehler blockiert den Lauf nicht, und dann bricht er ab~~ — erledigt

  **Erledigt am 2026-11-15.** Beide Mismatch-Checks (`Tunnel` und `FunctionCall`-Parameter) sind
  jetzt `Severity::Error` und heissen **E8**, in Anlehnung an E7. Die drei Abbruchstellen in
  `src/eval.rs` bleiben als Netz gegen einen Fehler im Checker und sagen das im Kommentar.
  *„A constraint is a statement and not a gate"* ist in `lint.rs` zurückgenommen und in
  `infer.rs` auf den Editor eingeschränkt (ein Edge wird weiterhin nicht abgelehnt, der Lauf schon);
  `model/node.rs` sagt beim `Tunnel` dasselbe. Nebenbei: die Doc-Kommentare von `Severity::Error`/
  `Warning` stimmten schon mit E7 nicht mehr (*„missing rather than merely wrong"*) und sind
  umgeschrieben, und `check_match` hiess im Doc-Kommentar noch *„W1 and W2"*.

  **Gefunden am 2026-10-10** beim Durchgang durch §3.1 der Arbeit. Es ist die zweite Abweichung
  dieser Liste, die eine **Behauptung der Arbeit** verletzt — und die erste, die sie *zweimal*
  verletzt. Sie stand vorher auf keiner Liste.

  **Was die Arbeit an drei Stellen sagt:**

  - §3.1.4 *Type Checking and Type Errors* kennt **zwei** Typfehler: *unexpected input type* und
    *non-exhaustive patterns*.
  - §3.3 sagt, auswertbar sei ein Ausdruck erst, wenn der Graph valid und complete ist *„and there
    is no type pending or in error"*.
  - §3.3.1 *Every evaluation terminates and can be repeated* sagt: **„There are no aborts; instead,
    failing operations produce `none`."**

  **Was der Prototyp tut:**

  | | Severity | Fundstelle |
  |---|---|---|
  | non-exhaustive Match | **Error** | `src/lint.rs:436` |
  | `Tunnel` lässt Typ X durch, Y kommt an | **Warning** | `src/lint.rs:284` |
  | `FuncCall`: Parameter nimmt X, Y kommt an | **Warning** | `src/lint.rs:319` |

  Blockieren tun nur Errors (`src/main.rs:8126`, `blocking()`; benutzt in `main.rs:6147` als
  `let startable = !diagnostics.blocking()`). Ein Ausdruck mit einem *unexpected input type* läuft
  also — gegen §3.3.

  **Und dann bricht er ab.** `eval_value_for_function_call` hat für die falsche Wertform keinen Arm
  und fällt auf `_ => Err(Self::argument_error(...))` durch, also auf *„function + cannot be applied
  to (…)"*. Das ist ein Abbruch, und §3.3.1 sagt, es gibt keine. Die **deklarierten** Fehlschläge
  machen es dagegen richtig: Division durch Null, `charAt` out of bounds und `substr` out of bounds
  liefern alle `Produced::none_because(...)`.

  **[!] NACHGETRAGEN AM 2026-10-12, beim §3.3-Durchgang der Arbeit: es sind DREI Abbruchstellen,
  nicht eine, und der Satz „die falsch getypte Anwendung ist der einzige Pfad" war zu eng.**
  Zeilennummern am Code gegengeprüft (die hier genannte 484 war veraltet):

  | Stelle | Meldung | Auslöser |
  |---|---|---|
  | `src/eval.rs:533` | *function … cannot be applied to (…)* | `concat`-Arm, falsche Wertform |
  | `src/eval.rs:561` | *function … cannot be applied to (…)* | allgemeiner Fallthrough |
  | **`src/eval.rs:401`** | **„no pattern matched value {}"** | **ein `Match`, dessen Muster den ankommenden WERT nicht treffen** |

  Die dritte ist dieselbe Lücke aus einer anderen Richtung: ein `Tunnel` reicht einen Wert, den
  seine Deklaration nicht deckt, ungeprüft durch (`src/eval.rs:367`), und die Arme des `Match` im
  Zweig sind gegen den **deklarierten** Typ auf Exhaustiveness geprüft (`src/lint.rs:422`) — der
  tatsächliche Wert trifft dann kein Muster. Der Fix unten (beide Warnings → Error) schliesst sie
  mit, **aber nur, wenn sie beim Nachziehen mitgeprüft wird**; deshalb steht sie hier und nicht nur
  im Fliesstext.

  ### Zu tun (Ergänzung 2026-10-12)

  - [x] Nach dem Severity-Wechsel prüfen, dass `src/eval.rs:401` für einen lint-reinen Graphen
        unerreichbar ist — und den Arm wie die anderen zwei behalten, als Netz gegen einen Fehler
        im Checker. Erledigt am 2026-11-15: ein `Tunnel`-Ausgang trägt immer den deklarierten Typ
        (`infer.rs`, `ENode::Tunnel`-Arm), mit E8 liegt der ankommende Wert in dieser Deklaration,
        und E7 deckt sie. Unerreichbar unter der Annahme, dass `value_matches_type` und
        `claimed_span` übereinstimmen — genau das fängt das Netz, wenn nicht.

  **Entschieden am 2026-10-10 (Autor): (a) — der Mismatch wird blockierend.** Die Alternative (b)
  war, dem Evaluator ein `none` für die falsch angewandte Funktion zu geben; dann stimmte §3.3.1
  wieder, aber §3.3 müsste abgeschwächt werden, und eine statisch getypte Sprache führte ein
  Programm aus, von dem der Checker weiss, dass es nicht typt. Dazu trägt §3.3 den ganzen Workflow
  von Kapitel 5 (*„Only the type check blocks evaluation"*, `05:155`), dessen §5.1 *An Expression
  with a Type Error* heisst.

  **[!] Die Begründung im Quelltext kehrt sich damit um**, und das ist der eigentliche Eingriff:
  `lint.rs:280` schreibt heute *„worth saying, and not worth refusing: ‚a constraint is a statement
  and not a gate'"*. Diese Haltung wäre tragfähig, wenn der Evaluator ein `none` hätte — er hat
  keines. Also ist eine Constraint hier eine Tür, und der Kommentar muss das sagen statt das
  Gegenteil. `lint.rs:436` argumentiert für E7 schon richtig: *„a run that cannot finish is a run
  that cannot start."*

  ### Zu tun

  - [x] `src/lint.rs:284` und `src/lint.rs:319` von `Severity::Warning` auf `Severity::Error`.
        Erledigt am 2026-11-15, dabei W4 → E8.
  - [x] Die Begründungskommentare an beiden Stellen umschreiben — die Regel ist jetzt dieselbe wie
        bei E7, und der Satz *„a constraint is a statement and not a gate"* ist zurückgenommen.
  - [x] Prüfen, ob die Meldung doppelt kommt, wenn **nichts** ankommt: ein unverbundener Eingang
        ist schon E2, dort darf nicht zusätzlich der Mismatch melden. Kommt sie nicht:
        `incoming_anchor_type` ist für einen unverbundenen Eingang `None`, und E8 überspringt ihn.
  - [x] `src/model/function_declaration.rs`: `=` und `!=` deklarieren **keinen** Parametertyp
        (`any()`), ein Mismatch ist dort also nicht definiert. Die neue Regel darf diese zwei nicht
        versehentlich blockieren. Tut sie nicht: `parameter.r#type` ist `None`, E8 überspringt den
        Parameter, und der Kommentar sagt das jetzt.
  - [x] Danach ist `_ => Err(Self::argument_error(...))` in `src/eval.rs` für den Typfehlerfall
        unerreichbar. Den Arm **behalten** — als Netz gegen einen Fehler im Checker, nicht gegen
        die Sprache — und den Kommentar darüber entsprechend umschreiben, so wie §2 es für den
        `visiting`-Guard vorsieht.
  - [x] Danach stimmt §3.3 wieder, und §3.1.4 trägt wieder zwei gleichrangige Typfehler.

---

## 12. ~~`State::trace` wird von niemandem gelesen, und ein Doc-Kommentar behauptet das Gegenteil~~ — erledigt

  **Erledigt am 2026-11-28: Kommentar zurückgenommen.** `lint.rs` nennt für `Severity::Note` nur
  noch den `CastKind::Partial`-Cast als Quelle. `State::trace` bleibt als Datenstruktur mit
  denselben Invarianten; einen Verbraucher gibt es weiterhin nicht, und das behauptet jetzt auch
  kein Kommentar mehr.

  **Gefunden am 2026-10-12** beim §3.3-Durchgang der Arbeit. Kein Widerspruch zu einem Satz der
  Arbeit — als Datenstruktur ist der Trace vorhanden und korrekt. Was fehlt, ist jeder Verbraucher.

  **[!] UND DIE ARBEIT SPRICHT SEIT DEMSELBEN TAG NICHT MEHR VOM TRACE.** §3.3.4 ist vollständig
  gestrichen (Entscheidung des Autors: für die Aussagekraft der Arbeit irrelevant; dazu das
  Hausregel-Argument, dass eine Diagnose des Editors keine Eigenschaft der Sprache ist und in einem
  Spezifikationskapitel nichts zu suchen hat — dieselbe Linie, die `remark` schon getroffen hat).
  Begründung und Wortlaut liegen in `../bsc-thesis/99-trash.tex`, Abschnitt *Der Evaluation Trace*.
  **Dieser Punkt ist dadurch eine reine Implementierungsfrage geworden** — es gibt keine Aussage der
  Arbeit mehr, die er einhalten oder verletzen könnte. Dass er auf der Liste bleibt, hat einen
  anderen Grund: der Doc-Kommentar in `src/lint.rs` behauptet weiterhin etwas, das nicht stimmt.

  - `grep -rn "trace" src/` findet ausserhalb von `src/eval.rs` nur Prosa in Kommentaren. Die
    Werte erreichen den Schirm (`eval.rs:794` → Bänder und Linien, `main.rs:6268` → die
    Schritt-Frontier als Label), die **Gründe** nicht.
  - **`src/lint.rs:55--61` sagt, sie seien sichtbar:** die Trace-Gründe seien *„already keyed by
    node id and today only visible when the caret stands on the node"*. Kein Codepfad zeigt sie.
    Das ist ein Kommentar, der eine Fähigkeit behauptet, die es nicht gibt.

  Die Invarianten des Felds sind dagegen sauber durchgesetzt und sollen so bleiben: `Produced::reason`
  ist privat mit `none_because` als einzigem Setter (`eval.rs:28`), `with_produced` ist der einzige
  Schreiber (`eval.rs:167`), und ein Knoten, der ein `none` bloss weiterreicht, trägt keinen Eintrag
  (`eval.rs:186`, `eval.rs:619`) — *„the reason belongs to the operation that failed, and the edges
  already show the way back to it."* **Dieser Doc-Kommentar hat beim §3.3-Durchgang eine Formulierung
  der Arbeit geliefert** und ist die Begründung dafür, dass §3.3.4 die Inputs nicht mehr beansprucht.

  ### Zu tun

  - [x] Entweder den Grund am Knoten anzeigen, wenn der Caret darauf steht — das ist, was
        `lint.rs:55--61` behauptet und was die Severity `Info` dort vorbereitet —, oder den
        Kommentar zurücknehmen. Beides ist vertretbar; **beides unverändert zu lassen, ist es
        nicht**, weil der Kommentar sonst die nächste Person in die Irre führt.
  - [x] ~~Falls angezeigt wird:~~ Hinfällig, es wird nicht angezeigt. die Arbeit verlangt nichts darüber — seit §3.3.4 gestrichen ist, gar
        nichts mehr —, also ist es eine freie Implementierungsentscheidung und kein Nachziehen.

  **Nachtrag 2026-10-12: die Arbeit zeigt `trace` nicht mehr.** Das Listing in
  `fig:implementation-eval-step` führte das Feld mit — und machte damit die eigene Caption falsch,
  die *„A `State` is **one** table of produced values"* sagt. Die Zeile ist aus dem Listing
  entfernt, weil §3.3.4 (*Evaluation Trace*) aus Kapitel 3 gestrichen ist: das Listing führte
  Vokabular ein, das die Arbeit nicht mehr führt. **Die Entscheidung oben ist damit vollständig
  frei** — die Arbeit verlangt in keiner Richtung etwas, und `trace` kommt im gedruckten Rumpf
  nicht mehr vor.

---

## 13. Notiz, kein Mangel: ein `Match` produziert einen Schritt nach seinem Zweig-`Output`

  **Gefunden am 2026-10-12.** `eval.rs:300--314` liest den Wert des Zweig-`Output` aus
  `self.node_ids_to_values`, also aus dem Zustand **vor** dem Schritt. Produziert der Zweig-`Output`
  in Schritt *n*, sieht der `Match` ihn dort noch nicht und setzt sich erst in *n+1*.

  **Das ist richtig so, und zwar regelkonform:** die zweite Schrittbedingung („jeder gefragte
  Knoten hat produziert") wird überall am Vorzustand gemessen, und der `Match` ist keine Ausnahme
  davon. §3.3.1 hat bis zum 2026-10-12 das Gegenteil behauptet (*„in the same step the whole
  `Match`'s evaluation is finished"*) und ist nachgezogen worden — der Text sagt jetzt *„produces in
  the step after that branch's `Output`"*.

  **[!] Deshalb steht es hier: die naheliegende „Optimierung" — den Output-Wert aus dem Teilergebnis
  lesen und den `Match` im selben Schritt setzen — würde den Text wieder falsch machen.** Wer sie
  vornimmt, ändert eine Regel der Sprache und nicht eine Implementierung, und muss §3.3.1
  mitändern.

  **Folge für die Arbeit, noch offen:** jede ausgerechnete Schrittzahl für ein Programm mit `Match`
  ist um die Zahl der Matches zu niedrig. Betrifft die drei `\todo{?}` in `fig:demo-steps`
  (Kapitel 5 leitet zehn Schritte her, bei zwei Matches sind es zwölf). Das ist ein Punkt der
  Arbeit, nicht des Prototyps.

---

## 14. ~~Zwei Edits mutieren den gespeicherten Knoten an Ort und Stelle~~ — erledigt

  **Erledigt am 2026-11-28.** Beide Edits sind jetzt Builder auf `LayoutGraph` mit `&self ->
  Option<Self>`, wie `plus_arm_row`: `with_node_type` und `with_input_name` (`src/layout.rs`) bauen
  den Knoten aus den übrigen Feldern des alten neu und schreiben ihn über
  `with_node_replaced_anywhere`, das rekursiv durch alle `sub_layouts` geht und in jedem Graphen
  `ExprGraph::with_node_replaced` aufruft — ein Knoten in einem Zweig wird also ebenso erreicht wie
  vorher über `find_node_graph_mut`. `None` heisst wie vorher: kein solcher Knoten, oder einer ohne
  Typ bzw. ohne Namen. `set_node_type` und `set_input_name` in `main.rs` (der Text hier nennt die
  zweite noch `set_source_name`) setzen nur noch den neuen Baum ein und rufen `resettle`, genau wie
  die Aufrufer der `plus_*`-Builder; ihre Signatur und ihr Rückgabewert sind gleich geblieben,
  darum ändern sich weder `apply_prompt_action` noch `example.rs`. `find_node_graph_mut` hatte
  danach keinen Aufrufer mehr und ist gelöscht; der Doc-Kommentar von `find_node_graph` sagt, warum
  es keinen `_mut`-Zwilling gibt. Test: `layout::tests::retyping_returns_a_new_tree` (der neue Baum
  trägt den Typ, der alte nicht).

  **[!] „Strukturell unmöglich" nur mit Einschränkung:** `root_graph_mut` und `resolve_context_mut`
  bleiben, aber beide werden nur benutzt, um einen ganzen Scope durch das Ergebnis eines Builders zu
  ersetzen (`*target = new_layout`), nicht um in einen Knoten zu schreiben. Und die Felder von
  `LayoutGraph` und `ExprGraph` sind `pub`, ein `nodes.get_mut` bleibt also möglich — es gibt nur
  keine Stelle mehr, die es tut.

  **Gefunden am 2026-10-12, beim Durchgang durch Kapitel 4.** Die Arbeit sagt in §4.3 zwei Dinge,
  und beide sind heute falsch:

  > *„The state is **immutable**: each edit results in a full modified copy of the previous
  > state."*
  >
  > *„A node is **never modified in place**: an edit replaces it with a new node."*

  **Für jeden `plus_*`-Builder stimmt es** — die Signatur ist `&self -> Self`, und `graph` wird auf
  jedem Pfad geklont. Zwei Edits gehen aber nicht über einen Builder:

  - `set_node_type` (`main.rs:3924`) nimmt `state: &mut GraphState`, greift über
    `find_node_graph_mut` (`layout.rs:3206`) auf `graph.nodes.get_mut(node_id)` zu und schreibt
    `*r#type = make_etype(…)` — `main.rs:3940` und `main.rs:3950`.
  - `set_source_name` (`main.rs:3961`) ebenso, mit `*current = name.to_string()` (`main.rs:3968`).

  **`with_node_replaced` — die Funktion, die der Satz der Arbeit beschreibt — hat drei
  Aufrufstellen** (`layout.rs:2351`, `:2535`, `:2652`), und **keine davon ist eine Typ- oder eine
  Namensänderung**.

  **[!] Das sind genau die zwei Edits, aus denen die Vorführung in §5.3 besteht:** einen Typ
  deklarieren und einen Wert tippen. Das Kapitel führt also zwei In-Place-Mutationen als Beispiele
  einer unveränderlichen Architektur vor, und nichts im Text oder im Build sagt das.

  **Entscheidung vom 2026-10-12 (der Autor): der Prototyp zieht nach, der Text bleibt.** Damit ist
  §4.3's Satz eine Aussage über den **Abgabestand**, und sie wird wahr, sobald dieser Punkt
  erledigt ist. **Bleibt er offen, sind zwei Sätze in §4.3 falsch** — und das ist der eine Punkt
  dieser Liste, der das von sich sagen muss, statt nur eine Abweichung zu sein.

### Zu tun

  - [x] `set_node_type` und `set_source_name` auf `&self -> Self` umstellen und über
        `with_node_replaced` schreiben, wie die sieben `plus_*`-Builder es tun.
  - [x] Danach `find_node_graph_mut` prüfen: braucht sie keine andere Stelle mehr, fällt sie weg —
        und mit ihr der einzige `_mut`-Zugang zum gespeicherten Graphen, was den Fehler
        strukturell unmöglich macht statt ihn nur zu beheben. Dasselbe Muster, mit dem
        `incoming_edge` seine Invariante hält.

---

## 15. ~~Der Doc-Kommentar von `depth_cue.rs` begründet sich mit der Nicht-Default-Projektion~~ — erledigt

  **Erledigt am 2026-11-28.** `04:180` begründet jetzt: die Konvergenz ordnet eine lange
  Kantenstrecke, trennt aber nicht zwei Flächen, die sich an einem Punkt auf dem Schirm
  überlappen — das übernimmt die Abdunklung, zusätzlich und nicht statt. Der Kopf von
  `depth_cue.rs` trägt dieselbe Begründung und nennt die orthographische Option als den Fall ganz
  ohne Konvergenz.

  **Gefunden am 2026-10-12.** `depth_cue.rs:5--8` rechtfertigt den Tiefen-Pass so:

  > *„The cost of that choice is that the picture holds no shading gradient at all, and **a parallel
  > projection takes away the last geometric cue on top**: a still frame flattens…"*

  **Die Default-Ansicht ist aber nicht parallel.** `camera.rs:180--186` sagt zu
  `SEMI_ORTHO_DEPTH_RATIO = 4.5`: *„about a thirteen-degree field of view: **enough convergence to
  read depth by**, far too little to bend the picture"*, und `ViewProjection::Default` ist die
  `ObliquePerspective`. Parallel ist `ViewProjection::Orthographic`, und das ist die
  **Nicht-Default**-Option.

  Der Kommentar ist damit wahr für die orthographische Option und als Begründung des Passes
  veraltet. **Kein Mangel am Verhalten** — der Pass ist aus einem anderen, gültigen Grund richtig:
  die Konvergenz ist bewusst schwach, ordnet eine lange Kantenstrecke und nicht zwei Flächen, die
  sich an einem Punkt auf dem Schirm überlappen.

  **[!] Die Arbeit hat genau diese veraltete Hälfte geerbt und ist am 2026-10-12 nachgezogen.**
  §4.4.1 listete `convergence` unter *„Three cues … are **unavailable**"* und verwies dafür auf
  §3.2.6, das das Gegenteil sagt. Der Text liest jetzt *„present but slight by design …, so it
  orders a long run of edges rather than two surfaces meeting at one point on screen"*. **Von den
  zwei Code-Kommentaren und dem Thesis-Satz sind damit zwei richtig und einer offen.**

  **[!] Korrektur vom 2026-10-24, und sie macht den Punkt erst ausführbar: BEIDE Verweise des
  Absatzes darüber zeigen ins Leere.**

  - **§4.4.1 gibt es nicht mehr.** §4.4 ist am 2026-10-20 aufgelöst worden; der Tiefenhinweis steht
    jetzt in §4.4 `Depth Darkening`, `04:169--185`.
  - **Die Formulierung, die hier der Arbeit zugeschrieben wird, steht nicht im Manuskript.**
    Gemessen über `0*.tex`, `9[12]*.tex` und `figures/*.tex`: *„so it orders a long run of edges
    rather than two surfaces meeting at one point on screen"* kommt **null** mal vor. `04:180` sagt
    nur *„present but slight by design (Section~3.2.6)"* und begründet nichts.

  **Der Punkt ist damit zwei Schritte und nicht einer, und der erste gehört der Arbeit**: die
  Begründung muss erst geschrieben werden, dann kann der Code-Kommentar sie übernehmen. Wer nur die
  alte „Zu tun"-Zeile las, suchte nach einer Vorlage, die es nicht gibt.

### Zu tun

  - [x] **In `04:180` den begründenden Halbsatz ergänzen**: die Konvergenz ist bewusst schwach, weil
        sie eine lange Kantenstrecke ordnet und nicht zwei Flächen trennt, die sich an einem Punkt
        auf dem Schirm überlappen. **Änderung an der Arbeit, nicht am Code.**
  - [x] Danach `depth_cue.rs:5--8` auf denselben Wortlaut bringen — nicht mehr *„a parallel
        projection takes away the last cue"*, sondern die schwache Konvergenz als Grund. Erst dann
        tragen Code und Arbeit dieselbe Begründung.

---

## 16. ~~Die literale Stapelordnung ist nicht implementiert~~ — erledigt

  **Erledigt am 2026-11-27.** `render.rs::literal_order` ist der zweite Schlüssel,
  `ordered_supported_leaves` vergleicht mit `sort_by` Typart und Wert in einem Vergleich.
  `Integer` wird als Zahl verglichen (`10` über `9`), alles andere umgekehrt nach dem geschriebenen
  Literal — `Bool` eingeschlossen, weil `"true"` hinter `"false"` sortiert. Ein Basistyp neben einem
  Literal seiner Art kommt nach `normalize_leaves` nicht vor; falls doch, steht das Band über den
  Werten. Tests: `render::tests::leaves_stack_by_kind_then_value` (die Ordnung aus
  `notation-typeorder.tex`, aus gemischter Zweigreihenfolge) und `integers_compare_as_numbers`.
  **Offen in `../bsc-thesis`:** `CLAUDE.md` nennt die literale Ordnung dort noch als nicht
  implementiert.

  **Gefunden am 2026-10-19** beim Kapitel-3-Durchgang, und es ist nach §10 und §11 die dritte
  Abweichung, die einen **Satz der Arbeit** verletzt und nicht ein Bild.

  §3.2.3 sagt: *„The cases of a sum type have a fixed order, and an author cannot rearrange them."*
  Darunter stehen zwei Ebenen:

  - **Basistypen** — `String`, `Integer`, `Char`, `Bool`, `None`. **Implementiert und exakt**:
    `render.rs::type_order` liefert `None=0, Bool=1, Char=2, Int=3, String=4`, und `render.rs:818`
    sortiert absteigend danach. Das ist genau die Reihenfolge der Arbeit.
  - **Literaltypen** — *„descending by value --- strings and characters in reverse alphabetical
    order, integers from high to low, `true` above `false`."* **Nicht implementiert.** `type_order`
    schlüsselt allein nach der Typart, und `sort_by_key` ist stabil, also behalten zwei Literale
    desselben Basistyps die Reihenfolge, in der sie ankommen — und die ist die Zweigreihenfolge aus
    `infer::normalize_leaves` (Einfügereihenfolge, `infer.rs:316--357`). **Nichts in `src/`
    vergleicht zwei Literalwerte.**

  **[!] Damit ist der Satz der Arbeit heute falsch**: ein Autor *kann* die Reihenfolge zweier
  Literale eines Basistyps ändern, indem er die Zweige umordnet. Entscheidung wie bei §11 und §14 —
  der Prototyp zieht nach, der Text steht.

  **[!] `CLAUDE.md` war hier nur zur Hälfte richtig** und ist am selben Tag korrigiert: es hielt
  fest, *„die literale Stapelordnung ist nicht implementiert (nichts in `src/` vergleicht zwei
  Literalwerte)"* — der zweite Teil stimmt, der erste galt pauschal für beide Ebenen. Die
  Basistyp-Ordnung ist implementiert.

### Zu tun

  - [x] In `render.rs` die Sortierung um einen zweiten Schlüssel erweitern: innerhalb einer Typart
        nach Wert absteigend. `String`/`Char` umgekehrt alphabetisch, `Integer` hoch nach niedrig,
        `true` über `false`. `None` hat nur einen Wert und braucht keinen.
  - [x] Der zweite Schlüssel muss **im selben Vergleich** greifen, nicht in einem zweiten Lauf,
        sonst entscheidet weiter die Stabilität und damit die Zweigreihenfolge.
  - [x] Gegenprobe an `figures/notation-typeorder.tex`: die dort gezeichnete Ordnung
        `"b" "a" 7 3 'b' 'a' true false none` ist die Sollordnung.

---

## 17. ~~Der `Output` wird bei `y = 0` nicht festgehalten~~ — erledigt

  **Erledigt am 2026-11-27**, an beiden Türen: `settle_output` schreibt `pos.y = 0`, und
  `move_node_delta` nimmt dem `Output` X und Y aus dem Zug und lässt ihm nur die Z-Regel, die er
  vorher schon hatte. Test: `layout::tests::output_holds_x0_y0`.

  **Gefunden am 2026-10-19.** §3.2.4 und Anhang A.2 sagen beide, der `Output` sitze bei `x = 0`,
  `y = 0` und exklusiv auf dem grössten `z` seines Volumens.

  `layout.rs::settle_output` schreibt `pos.x` und `pos.z` und **nie `pos.y`**. `move_node_delta`
  klemmt `Input` und `Tunnel` namentlich auf `(x,0,0)` und den `BranchInput` auf `IVec3::ZERO`;
  der `Output` fällt in den `_ =>`-Zweig, der nur Z beschränkt. Ein Y-Schritt auf dem `Output` schiebt
  ihn also eine Ebene tiefer, und nichts holt ihn zurück — anders als in X, das der nächste
  Settle-Lauf zurücksetzt.

  **Nicht dasselbe wie §3**: dort geht es um die Z-Monotonie der Anordnung insgesamt, hier um die
  feste Position eines einzelnen Knotens.

### Zu tun

  - [x] In `settle_output` auch `pos.y = 0` schreiben. Eine Zeile.
  - [x] Prüfen, ob `move_node_delta` den `Output` zusätzlich klemmen soll, damit der Zustand
        zwischen Edit und Settle gar nicht erst entsteht. → Ja, X und Y.

---

## 18. ~~Zwei Doc-Kommentare behaupten einen Stand, den es nicht mehr gibt~~ — erledigt

  **Erledigt am 2026-11-28.** (a) war schon vorher behoben: `camera.rs` sagt bei
  `CameraMode::Bound` nur noch *„the orientation is fixed"*, die Projektion steht bei
  `ViewProjection`. (b) Der Satz über den Trace in `model/type.rs` ist gestrichen.

  **Gefunden am 2026-10-19.** Beide sind reine Kommentardefekte — kein Verhalten ist betroffen —
  und beide stehen in genau der Datei, in der jemand eine Aussage der Arbeit gegenprüfen würde.

  **(a) `camera.rs:26`** sagt von `CameraMode::Bound`: *„The orientation is fixed, the projection is
  **orthographic**."* Acht Zeilen tiefer sagt `ViewProjection::Default`: *„Oblique, **with a little
  convergence eased in**."* Der Kommentar stammt aus der Zeit vor der Abspaltung von
  `ViewProjection`.
  **[!] Das ist der Kommentar, der den dokumentierten Fehler schon einmal verursacht hat:** wer
  §3.2.6 von diesem Kopf aus prüft, schliesst, die Default-Projektion sei parallel und die
  Konvergenz in der Arbeit falsch. Genau das ist am 11.10. passiert und musste am 12.10.
  zurückgenommen werden, nachdem die Scher-Matrizen gelesen waren.

  **(b) `model/type.rs:24`** schickt das *Warum* eines `none` weiter an *„the evaluator's trace"*.
  §3.3.4 *Evaluation Trace* ist am 2026-10-12 vollständig gestrichen, und `State::trace` liest
  ohnehin niemand (§12). Der Kommentar zeigt damit auf eine Einrichtung, die weder in der Arbeit
  noch sichtbar im Prototyp existiert.

### Zu tun

  - [x] `camera.rs:26` auf den Stand bringen: gebundener Modus, feste Orientierung, Projektion
        **oblique mit schwacher Konvergenz**; `Orthographic` ist die Nicht-Default-Option.
  - [x] `model/type.rs:24` umschreiben oder den Verweis streichen. §3.3.1 sagt nur, dass
        fehlschlagende Operationen `none` erzeugen, und §3.1.2 behauptet nirgends, ein `None` trage
        eine Begründung.
  - [x] Zusammen mit §12 und §15 erledigen — alle drei behaupten einen alten Stand.

---

## 19. ~~`04:41` druckt eine Downloadgrösse, die kein Artefakt im Repo hat~~ — erledigt

  **Gefunden am 2026-10-24** bei der Faktenprüfung von Kapitel 6 gegen den Prototyp. `04:41` sagt:
  *„The WebAssembly download of the browser target is 26 megabytes compressed."*

  Gemessen:

  - In `dist/` liegt **ein** `.wasm`, vom 26.09.: 101.213.901 Bytes, gzip **20.165.406** (20,2 MB).
    Es ist ein **Debug**-Build — in `target/wasm32-unknown-unknown/release/` liegt kein
    `expression-visualizer.wasm`.
  - Die 26 sind eine handgeschriebene Konstante: `index.html:63`,
    `const APPROX_TOTAL = 26 * 1024 * 1024;` — der Nenner des Ladebalkens, und der Kommentar
    darüber nennt sie selbst einen *estimate*.
  - **Kein Artefakt im Repo gzippt auf 26 MB.**

  **[!] Die Zahl ist damit keine Angabe, sondern eine Schätzung, die als Angabe gedruckt wird.**
  `CLAUDE.md` lässt Angaben ausdrücklich stehen (26 MB, 400 ms Tween) und unterscheidet sie von
  Messungen, die ihre Umstände brauchen — aber eine Angabe muss reproduzierbar sein, sonst ist sie
  die Messung ohne Umstände, die die Hausregel verbietet. Kein Mangel am Verhalten; ein gedruckter
  Satz ohne Deckung.

  **Gemessen am 2026-11-29** am Release-Build in `dist/` (`trunk build --release` vom 28.11.,
  `data-wasm-opt="s"`, keine `.debug_*`-Sections): 30.869.172 Bytes roh. gzip je Stufe:
  `-1` 10.033.697 · **`-5` 8.988.873** · `-6` 8.893.878 · `-9` 8.862.022. Massgeblich ist `-5`:
  der Server (`nix-configuration/modules/nginx-acme.nix`) setzt `recommendedGzipSettings`, und das
  ist `gzip_comp_level 5`. **Die Angabe ist damit neun (dezimale) Megabyte** — die 26 waren fast
  das Dreifache, vermutlich aus der Zeit vor `opt-level = "s"`/wasm-opt.

### Zu tun

  - [x] Einen **Release**-Build machen (`trunk build --release`) und die gzip-Grösse des `.wasm`
        messen. → siehe oben, 9,0 MB.
  - [x] `04:41` (heute `04:40`) auf die gemessene Zahl setzen **und `index.html:63` mitziehen**,
        damit der Ladebalken denselben Nenner hat wie die Arbeit.
        → Prototyp-Seite erledigt: `APPROX_TOTAL = 9 * 1000 * 1000`, die MB-Anzeige zählt jetzt
        dezimal wie die Arbeit, der zweite Kommentar (*„some twenty-six megabytes"*) und
        `README.md` (*„about twenty-six megabytes"*) sind mitgezogen. Die Arbeit sagt seit
        2026-11-29 *„… is nine megabytes compressed."*
  - [x] Dabei an `app:build` denken: der Anhang nennt die Versionen, also dort prüfen, ob die
        Angabe eine Build-Variante benennen muss.
        → Nein. `app:build` nennt keine Versionen (die stehen im README), und *„the download of
        the browser target"* ist das, was die laufende Instanz ausliefert — und die ist der
        Release-Build aus dem Flake (crane, `--release=true`). Eine Debug-Variante wird nie
        heruntergeladen, also gibt es nichts zu unterscheiden.
  - [x] Nebenbefund, anderes Repo: `nix-configuration/modules/services/expression-visualizer.nix:41`
        sagte *„~89 MB raw; gzip brings it down to ~25 MB"* — derselbe veraltete Stand. Mitgezogen
        auf *„~31 MB raw; gzip (level 5) … ~9 MB"*.

---

## 20. Es gibt keine Persistenz, und das trifft die 25 Screenshots von Kapitel 5

  **Gefunden am 2026-10-24.** Erschöpfend geprüft: kein `serde`, `ron`, `toml` oder `bincode` in
  `Cargo.toml`; kein `Serialize`/`Deserialize`, kein `std::fs`, kein `localStorage` in `src/`.
  „New" (`main.rs:5622`) setzt nur zurück, und `GraphState::default` startet jede Sitzung aus
  `LayoutGraph::empty_with_root()`.

  **Kein Widerspruch zur Arbeit** — §6.1 führt die Serialisierung als Future Work, und das ist
  korrekt. Aber es hat eine Folge, die nirgends steht:

  **[!] Das 28-Knoten-Programm von Kapitel 5 kann nicht gespeichert werden.** Die 25 Screenshots in
  acht Abbildungen brauchen **zwei Programmzustände** (25 Knoten mit dem Typfehler, 28 nach dem
  Fix), die **drei Edits dazwischen** als Zwischenschritte, und **zwei Auswertungsläufe mit
  identischer Kamera**. Entweder entsteht das alles in **einer** Sitzung, oder das Programm wird für
  jede Sitzung von Hand neu gebaut.

### Zu tun

  - [x] Vor der Screenshot-Sitzung entscheiden: in einer Sitzung durchziehen, oder eine minimale
        Speicherung vorziehen. Ein `serde`-Dump genügt dafür — es muss **nicht** das Format sein,
        das §6.1 als Future Work beschreibt, denn das soll reviewbar sein und dieses nicht.
        **Entschieden am 2026-11-17: keins von beiden** — die Programme der Abbildungen werden
        hartkodiert und über einen „Examples"-Button abgerufen, siehe §23.
  - [ ] ~~Falls in einer Sitzung:~~ Hinfällig durch §23, bis auf die Edits *zwischen* den
        Zuständen, die live gefahren werden. Ursprünglich: falls in einer Sitzung: die Reihenfolge an der Bauanleitung am Kopf von `05-demo.tex`
        festmachen. Sie nennt die zwei Zustände knotenweise und die Anforderungen je Bild.
  - [x] Zusammen mit §10 denken: ohne Hotkey fürs Auswerten müssen die Läufe über die Buttons
        gefahren werden, und die gehören in keinen Screenshot der Notation.
        → §10 erledigt (2026-11-26): Läufe über `e`, `Ctrl+h`/`Ctrl+l`, und der Caret läuft im
        Lauf weiter, die Kamera folgt ihm.

---

## 21. ~~[!] Drei Knotenarten sind in der Arbeit umbenannt: `Source` → `Input`, `Sink` → `Output`, `BranchSource` → `BranchInput`~~ — erledigt

  **Erledigt am 2026-11-15**, und weiter als die Tabelle unten: umbenannt ist **jeder**
  Bezeichner, der die Knotenart meint (`settle_output`, `harmonize_match_outputs`,
  `EvalPhase::InputPrompt`, `EditTarget::InputName`/`InputType`, `INPUT_NAME_Z`,
  `collect_inputs`, `user_input_values`, …), dazu die Lint- und Eval-Meldungen. **Nicht**
  umbenannt ist `source` im Sinn des Kanten-Endes (`source_anchor_id`, `source_is_output`,
  `source_node_for_input`, `EdgeStrand::source_row`, …) — das ist der Produzent einer Kante und
  keine Knotenart. Die *source row* (Z = 0) heisst in den Kommentaren jetzt durchgehend
  *entry row*, wie es der Code an anderen Stellen schon sagte. Der Absatz zu „ein Volumen ist,
  wie ein Knoten von innen aussieht" samt den zwei Grenzen und dem FRP-Grund steht am `ENode`.

  **Entschieden und im Dokument ausgeführt am 2026-11-02.** Die Arbeit sagt die neuen Namen an
  allen Stellen; der Prototyp ist der abweichende Stand. `Tunnel` bleibt unverändert.

  **Der Grund ist nicht kosmetisch, und er gehört in den Code-Kommentar, wenn umbenannt wird.**
  `Source`/`Sink` war ein Erbe der FRP-Herkunft dieser Arbeit, und FRP ist aus Kapitel 2 und 3
  gestrichen — es steht nur noch in einem Satz in Kapitel 6 als Ausblick. Zwei Dinge sprachen
  gegen `Sink`: es war nach der Streichung ohne jede Begründung im Text, und es widerspricht dem
  Gebrauch in der FRP-Literatur selbst — Blackheath & Jones, *Functional Reactive Programming*
  (Manning 2016), benutzen `sink` ausschliesslich für das **Schreib**-Ende (gedr. S. 93 und
  S. 276), also funktional für das, was hier `Source` hiess.

  **Was die neuen Namen dafür einbringen, und das ist die Aussage, die der Code spiegeln soll:
  ein Volumen ist, wie ein Knoten von innen aussieht.** §3.2.4 sagt es jetzt in einem Satz — der
  `Output`-Knoten eines Volumens ist das Gegenstück zum einen Ausgangsanker, den der Knoten von
  aussen hat, und die Knotenarten bei `z = 0` sind die Gegenstücke seiner Eingangsanker. Deshalb
  die Namensgleichheit mit den Ankern, und deshalb ist sie Absicht und keine Kollision.
  Zwei Grenzen der Entsprechung, damit niemand sie im Code überdehnt: ein `Match` führt **n**
  Zweig-`Output` auf **einen** Ausgangsanker zusammen, und ein `Tunnel` hat am umgebenden Knoten
  **gar kein** Gegenstück — er greift daran vorbei.

  **Gemessen am Stand von heute**, `src/`:

  | Bezeichner | Vorkommen |
  |---|---:|
  | `Sink` (als Wort) | 103 |
  | `Source` (als Wort) | 130 |
  | `BranchSource` (als Wort) | 45 |
  | `sink_node_id` | 50 |
  | `ENode::Source` · `ENode::Sink` · `ENode::BranchSource` | 25 · 15 · 14 |
  | `source_order` · `source_index` | 3 · 3 |
  | `plus_source` · `plus_sink` | 2 · 1 |

  Betroffen sind acht Dateien: `model/node.rs`, `model/term_graph.rs`, `layout.rs`, `eval.rs`,
  `infer.rs`, `lint.rs`, `render.rs`, `main.rs`.

  **[!] Eine Stelle ist NICHT mechanisch, und sie ist der eigentliche Aufwand: `CellRole`
  kollidiert.** `layout.rs:16--20` definiert `CellRole::Input { index, leaf }` und
  `CellRole::Output { leaf }` für die **Ankerrollen** einer Zelle. Mit Knotenarten `Input` und
  `Output` stehen dann zwei verschiedene Dinge unter demselben Namen in derselben Datei.
  Die Arbeit hat das schon entschieden: `fig:implementation-datamodel` druckt das Enum seit heute
  als **`InputAnchor | OutputAnchor | Body | Name | Gap`**. `Role::Input` misst 7 Vorkommen,
  `Role::Output` 9.

  **[!] Und eine Reihenfolge-Abhängigkeit, die Screenshots kostet, wenn sie verletzt wird.**
  Die Knotenartnamen stehen als **UI-Strings** im Code und erscheinen damit in der Completion-Liste:
  `main.rs:522` (`(AddKind::Source, "Source")`), `main.rs:1217`/`:1223`, `lint.rs:184`/`:672`/`:684`.
  Drei Abbildungen von Kapitel 5 zeigen diese Liste (`fig:demo-fix-pattern` (b)/(c),
  `fig:demo-fix-constant` (b)), und `fig:notation-nodekinds` trägt die Knotenart im Panel-Titel.
  **Die Umbenennung muss also vor der Screenshot-Sitzung landen**, sonst drucken diese Panels die
  alten Namen.

### Zu tun

  - [x] `ENode::Source` → `ENode::Input`, `ENode::Sink` → `ENode::Output`,
        `ENode::BranchSource` → `ENode::BranchInput`. Reihenfolge zwingend: `BranchSource` vor
        `Source`, sonst entsteht `BranchInput` zweimal verschieden.
  - [x] `sink_node_id` → `output_node_id` (50 Stellen, zwei davon in
        `fig:implementation-datamodel` gedruckt und dort schon umbenannt).
  - [x] `source_order` → `input_order`, `source_index` → `input_index`, `plus_source` →
        `plus_input`, `plus_sink` → `plus_output`.
  - [x] **`CellRole::Input` → `CellRole::InputAnchor`, `CellRole::Output` →
        `CellRole::OutputAnchor`.** Nicht aufschieben — ohne das heissen Knotenart und Zellrolle
        gleich, und `layout.rs` ist die Datei, in der beide vorkommen.
  - [x] Die UI-Strings mitnehmen (`main.rs:522`, `:1217`, `:1223`; `lint.rs:184`, `:672`, `:684`),
        **vor** der Screenshot-Sitzung (§20).
  - [x] Doc-Kommentare gegenlesen, die die alten Namen tragen und dabei eine Aussage machen —
        `render.rs` (*„Mirror of the drawn-only input a Source hangs against the front face"*,
        *„Mirror of the Sink: one anchor and nothing else"*), `layout.rs` (*„the last layer belongs
        to the Sink alone"*, und der `CellRole::Body`-Kommentar, der den `Source` erklärt).
        Sie sind richtig, nur die Namen altern.
  - [x] Beim Umbenennen den Satz aus §3.2.4 als Kommentar an `ENode` setzen: ein Volumen ist, wie
        ein Knoten von innen aussieht. Das ist der Grund für die Namensgleichheit mit den Ankern,
        und ohne ihn liest sie sich wie ein Fehler.
  - [x] §17 zieht mit: er heisst *Der `Sink` wird bei `y = 0` nicht festgehalten* und meint jetzt
        den `Output`.
  - [x] §13 zieht mit: *ein `Match` produziert einen Schritt nach seinem Zweig-`Sink`* → `Output`.

---

## 22. ~~`node_at` wählt bei geteilten Zellen nach Hash-Reihenfolge~~ — erledigt

**Erledigt am 2026-11-28.** Die Regel steht jetzt einmal, in `LayoutGraph::claim_precedence`
(`src/layout.rs`): ein Schlüssel aus Nicht-Match, Stehen und umgekehrter Id, dessen grösserer Wert
die Zelle hält. `occupancy_map` und `node_at` lesen beide ihn; `node_at` filtert die Matches
weiterhin selbst heraus und nimmt unter den übrigen Treffern das Maximum. Test:
`layout::tests::node_at_does_not_depend_on_hash_order`.

Gefunden am 2026-11-15 beim Umsetzen von §6. `node_at` (`src/layout.rs:715`) gibt per `find_map`
über `layout_nodes` den ersten Knoten zurück, dessen Footprint die Zelle enthält. Wo sich zwei
Footprints eine Zelle teilen — was ein gesetteltes Layout legal stehen lässt (siehe §6, ein Knoten,
der nur hineinreicht, und `BranchInput`/`Output`) —, trifft ein Klick oder der Caret mal den einen,
mal den anderen, je nach Hash-Reihenfolge.

**Anders als `occupancy_map` nur Picking, nicht Layout:** alle Aufrufer sitzen in `main.rs`
(Selektion, Caret, Klick, `kind_allowed`), und die `is_none()`-Prüfungen in `kind_allowed` hängen
nicht an der Reihenfolge. Ins Layout geht kein Ergebnis von `node_at` ein.

### Zu tun

- [x] Dieselbe Regel wie `occupancy_map` anwenden: wer auf der Zelle steht, schlägt den, der nur
      hineinreicht, sonst die kleinere Id. Am einfachsten, indem `node_at` die Regel nicht
      wiederholt, sondern mit `occupancy_map` teilt — der Ausschluss der Matches bleibt
      `node_at`s eigener.

---

## 23. „Examples": die Programme der Abbildungen hartkodiert abrufbar

**Angelegt am 2026-11-17.** Antwort auf §20, ohne Serialisierung: neben „New" ein Button „Examples",
der ein Modal mit einer Liste öffnet — je Eintrag **Abbildungsnummer + Name** aus der Arbeit —, und
ein Klick lädt das Programm dieser Abbildung. Hinterlegt ist jedes Programm als Code. Kein
Widerspruch zu §6.1 der Arbeit: das ist kein Speichern und Laden, sondern ein Katalog von Beispielen.

**[!] Der Button heisst „Examples", nicht „Load" — entschieden am 2026-11-17.** „Load" verspricht
einen Dateidialog, also genau die Serialisierung, die die Arbeit als Future Work führt; auf einem
Screenshot sähe der Prototyp aus, als könne er speichern. „Presets" klingt nach Einstellungen.
„Examples" sagt, was die Liste ist, und bleibt richtig, wenn Einträge ohne Abbildung dazukommen.

### Wie es sein soll

- **Button** „Examples" in `spawn_ui` (`main.rs`, die Zeile mit `NewButton`), gleiche Optik
  (`chrome_button_node`), Marker `ExamplesButton`.
- **Modal** nach dem Muster von `ConfirmNew`: eine neue `EvalPhase`-Variante (`ExamplesPrompt`), ein
  `ModalKind`, Eintrag in `modal_is_open`, Abbrechen-Button. Eine Zeile je Abbildung, z. B.
  `3.22  The hotel bill before evaluation`.
- **Klick** ersetzt den `GraphState` und setzt alles zurück, was „New" zurücksetzt (Lauf, Caret,
  Selektion), über **denselben** Weg und nicht über einen zweiten.
- **Die Programme werden über die Edit-Operationen gebaut** (`plus_input`, `plus_match`,
  `plus_pattern_below`, `plus_tunnel`, `plus_edge`, …, jeweils mit `resettle`), **nie** über
  geschriebene Positionen. Grund: das Layout muss das sein, das der Editor selbst erzeugt (§6,
  Kanonizität) — ein Beispiel mit gesetzten Koordinaten könnte ein Bild zeigen, das kein Benutzer je
  zu sehen bekommt, und der Screenshot würde über den Prototyp lügen. Nebenbei bleiben die
  Beispiele damit typgeprüft und überleben Umbenennungen wie §21.
- Eigenes Modul `src/example.rs`; ein Beispiel ist eine `fn() -> GraphState` plus Metadaten.
- **[!] Die Nummern driften.** Das `main-thesis.aux` vom 03.11. kennt `fig:adt-kinds` (heute 2.2)
  noch nicht. Darum ist der **stabile Schlüssel das LaTeX-Label** (`fig:eval-before`), und die
  Nummer ist nur Anzeige. Vor der Screenshot-Sitzung gegen ein frisches Build abgleichen.
- Mehrere Abbildungen teilen sich ein Programm. Die Liste zeigt trotzdem **je Abbildung eine
  Zeile** — gesucht wird nach der Abbildung, nicht nach dem Programm —, und die Zeilen zeigen auf
  dieselbe Builder-Funktion.

### Auswahl: was hineingehört

Nummern nach dem Stand der `.tex`-Dateien am 2026-11-17. Programme laut den Kommentarköpfen der
jeweiligen `figures/*.tex` bzw. der Bauanleitung am Kopf von `05-demo.tex`.

| Beispiel | Abbildungen | Programm | Warum |
|---|---|---|---|
| **A** Division | 3.5 `fig:notation-frame` (rechtes Panel) | `a / b`, zwei `Integer`-Inputs → `Integer \| None` | Panel ist die Handzeichnung des Betreuers mit vertauschten Achsen, wird gegen ein Rendering getauscht |
| **B** Knotenarten | 3.11 `fig:notation-nodekinds` | `Constant 50`, `Input (0) nights : String`, `Output`, `FuncCall charAt`, `TypeCast String → Integer` | Aufnahmen vom September, zwei mit zu geringer Auflösung (Kopf der Datei) |
| **C** Match-Knotenarten | 3.12 `fig:notation-nodekinds-match`, 3.14 `fig:walk-branch` | `nights` → Cast → `Match { Integer: i * guests (Tunnel); None: "not a number" }` | 3.12 ist als **NEU AUFNEHMEN** markiert (zeigt noch `0`, Tunnel ohne Typzelle), 3.14 ist Platzhalter, gleiche Instanz |
| **D1** Typfächer erschöpfend | 3.15 `fig:notation-typefan` (a) | Kante `String \| Integer \| Char \| Bool \| None`, Muster `s, 3, i, c, true, false, n` | zwei Panels im gleichen Massstab — reproduzierbar nur als hinterlegtes Beispiel |
| **D2** Typfächer nicht erschöpfend | 3.15 `fig:notation-typefan` (b) | wie D1 ohne `i` und `true` | dito |
| **E** Normalisierung | 3.16 `fig:notation-normalisation` | `Match` mit drei Zweigen, die `3`, `Integer`, `None` liefern | Kopf schlägt einen Reshoot mit vier Zweigen vor (auch Duplikate zeigen) |
| **F** Hotelrechnung | 3.22 `fig:eval-before`, 3.23 `fig:example-eval-steps` | `nights * 50 + nights * guests * 3` | fünf Crops eines Renderings bei einem Zoom — braucht ein identisches Programm |
| **G** Match-Lauf | 3.24 `fig:example-eval-match` | `Input` Text → Cast → `Match` mit Mustern `1`, `i`, `n` | zwei Läufe, gleiche Kamera |
| **H0** Demo, Start (22 Knoten) | 5.1 `fig:demo-program`, 5.3 `fig:demo-clipping`, 5.4 `fig:demo-walk`, 5.5 `fig:demo-fix-pattern` (a) | Bauanleitung `05-demo.tex`, Zustand START | der Hauptgrund für §20 |
| **H1** Demo, nach Edit 1 (24) | 5.6 `fig:demo-fix-constant` (a) | START + Muster `None` mit `BranchInput` und `Output` | Startpunkt der zweiten Bildstrecke |
| **H2** Demo, nach Edit 2 (25) | 5.7 `fig:demo-fix-edge` (a) | H1 + `Constant "not a number"`, ohne Kante | Startpunkt der dritten Bildstrecke |
| **H3** Demo, fertig (25) | 5.8 `fig:demo-steps`, 5.9 `fig:demo-runs`; 3.17 `fig:caret-modes`, 3.18 `fig:projection-default`, 3.19 `fig:camera-query`, 3.20 `fig:crossing-depth-cue`, 3.21 `fig:contextual-clipping`, 4.4 `fig:implementation-depthcue` | Zustand FERTIG | Kap.-5-Läufe; für die sechs Platzhalter aus Kap. 3/4 siehe unten |

H0–H3 sind kumulativ: jeder Builder ist der vorige plus **ein** Edit. Damit kann keiner der vier
vom anderen abweichen, und die Bauanleitung wird genau einmal in Code übersetzt.

**Bewusst nicht dabei:** alle TikZ-Abbildungen (2.1, 2.2, 3.1–3.4, 3.6–3.10, 3.13, 4.1–4.3,
4.5–4.7) und 5.2 `fig:demo-expression` (Pseudocode) — sie sind gezeichnet, nicht aufgenommen.
Ebenso die **Zwischenpanels** von 5.5–5.7: sie zeigen ein Edit im Gange (Completion-Liste,
Insert-Mode), das wird live ab H0/H1/H2 gefahren und nicht als Zustand hinterlegt.

### Zu tun

- [x] Button, Modal und Lade-Pfad wie oben. Der Reset teilt sich den Code mit „New".
- [x] `src/example.rs` mit dem Katalog (Label, Nummer, Titel, Builder).
- [x] **H0–H3** zuerst — sie tragen die meisten Abbildungen und sind der Anlass von §20.
      Dabei das Demoprogramm vereinfacht: der innere Match wählt nur den Preis (`70 | 50`),
      `nights *` steht einmal dahinter — 22/24/25 statt 25/27/28 Knoten, `05-demo.tex` nachgezogen.
- [x] **C**, **F**, **B**, **A** — gebaut, Tests grün, Layout am Bild abgenommen (2026-11-26).
- [x] **G**, **E**, **D1/D2** — gebaut, Tests grün (2026-11-26).
      D1/D2 teilen sich das Label `fig:notation-typefan`; die Nummer (3.15a/b) unterscheidet sie.
- [x] Je Beispiel gegen die Arbeit prüfen: Knotenzahl (H0: 22, H1: 24, H2/H3: 25), Ausgangstyp,
      Ergebnis der Läufe (H3: `"3", true, 2 → 228`; `"x", true, 2 → "not a number"`). Steht als
      Test in `example.rs`, dazu je ein Lauf für A, C, E, F, G und die Erschöpfung von D1/D2.
- [x] **Nummern abgeglichen** am 2026-11-26 gegen `main-thesis.aux` vom 23.11.: alle 24 Einträge
      stimmen (3.5 bis 5.9).
- [x] **Layout, am Bild abgestimmt (2026-11-24 bis 26).** Weiterhin nur über Editor-Operationen
      gebaut — der Caret wird auf eine Zelle gesetzt und dort gebaut —, aber die Zelle ist nicht mehr
      immer die, die `behind` vorschlägt. Regeln, die dabei herausgekommen sind:
      - Leere Spalten zwischen Knoten, die sich am Schirm sonst überlappen (Inputs, Tunnel, B).
      - Die Input-Reihenfolge einer Funktion folgt der Lage der Erzeuger, nicht der Schreibweise der
        Arbeit: so kreuzt keine Kante am Knoten (`guests * nights` in F, `nights * 50`).
      - Eine Konstante steht direkt vor dem Input, den sie speist, und eine Kette wie die Steuer
        im Demoprogramm wird von hinten gelegt, damit sie am Ende nicht mit langen Kanten hängt.
      - Abstand zwischen Arm-Volumina über eine leere Arm-Zeile (`plus_arm_row`, C).
      Die Pseudo-Schreibweise der Arbeit ist dadurch nicht immer operandengleich — gewollt, sie ist
      kein Serialisierungsformat.
- [x] **G geklärt (2026-11-24, aus `eval-match-1.png`, `eval-match-integer.png` und
      `example-eval-match.tex:10–25`):** unbenannter `Input` (`[0]`) `: String` → Cast `Integer` →
      `Match` mit Armen `1`, `i`, `n`. Arm `1`: `Constant 70` → Output, der BranchInput liest
      nichts. Arm `i`: BranchInput direkt → Output. Arm `n`: `Constant 0` → Output. Kein Tunnel.
      Läufe: `"1"` → 70, `"3"` → 3, beide Panels bei Schritt 3. Das TikZ-Vorgängerprogramm
      (`1 => 70; Integer => nights*50 + …; None => 0`) gilt NICHT — Kopf und `03:685–687` folgen
      der Aufnahme.
- [x] **E geklärt, nur zur Hälfte:** `normalisation.png` zeigt nur das Ende — drei Stränge
      (Literal `3`, `Integer`, `None`), zwei Zellen heraus. Was der Match liest und was in den Armen
      steht, zeigt nichts. Kleinstes passendes Programm, wie G: `Input : String` → Cast → `Match`
      mit Armen `3`, `i`, `n`, jeder BranchInput direkt → Output (ein BranchInput trägt den Typ
      seines Arms, `infer.rs:769–788`). Der „Reshoot-Vorschlag" im Kopf (`:18–21`) ist nur ein
      Hinweis auf Duplikate; die einzige konkrete Vier-Arm-Fassung (`3, Integer, Integer, None`)
      stand in einer verworfenen Caption (Commit `ef8a1b4`). Ein zweites `Integer` müsste
      errechnet sein, z. B. `neg`.
- [x] **D1/D2: nicht rekonstruierbar, entschieden am 2026-11-25 für (a).** Kein Commit zwischen 14.09. und den
      Aufnahmen am 16.09., die PNGs sind eng um den Match geschnitten. Die Fünf-Fall-Kante kann
      nur der Ausgang eines ersten Match M1 sein (keine Funktion liefert mehr als zwei Fälle, ein
      Typ-Feld hält einen Typ; Literal-Konstanten zeichnen Linien, das Bild zeigt Bänder).
      (a) M1 mit Armen `s, i, c, b, n`, je BranchInput → Output — baut heute, kein Lint meldet
      die unerreichbaren Arme, aber das Programm ist semantisch schief.
      (b) M1 mit Armen, die wirklich laufen (Tunnel `String`, `charAt`, `=`, …) — ehrlich, aber
      grösser. Die Abbildung braucht nur, dass die Eingangskante von M2 stimmt.
- [x] **Entscheiden:** ob 3.17–3.21 und 4.4 H3 verwenden. → Ja, sind Listeneinträge auf H3.
      3.21 verlangt es ausdrücklich (Hotelrechnung aus Kap. 5 mit verschachteltem Match), 3.19
      verlangt Konjunktion **und** einen Match, und ein eigens gebautes Beispiel wäre laut
      `contextual-clipping.tex` „ein Ausdruck FÜR DIE VORFÜHRUNG".
- [x] **Entscheiden:** ob „Examples" wie „New" erst bestätigen lässt, dass der aktuelle Graph verloren
      geht. → Nein, so gebaut (`handle_example_option`): das Modal *ist* die Rückfrage, es hat
      einen Abbrechen-Button.
- [ ] Nicht Teil davon, aber der nächste Engpass derselben Sitzung: die Kamera. Gleicher Zoom und
      Winkel innerhalb einer Bildstrecke (Anforderung (b) in `05-demo.tex`) ist mit einem Beispiel
      für das Programm noch nicht gegeben. Erst ansehen, wenn es beim Aufnehmen stört.

---

## 24. ~~Die Modals sind nicht in `BINDINGS`, und zwei gehen nur mit der Maus~~ — erledigt im Prototyp

  **Erledigt am 2026-11-28, nach dem Vorschlag unten.** Die vier Dialoge stehen in `BINDINGS`,
  `Group::Dialog`, und alle vier gehen per Tastatur:

  | Taste | Dialog | Was |
  |---|---|---|
  | `Tab` / `Shift+Tab` | Werte | nächstes / voriges Feld |
  | `Return` / `Escape` | Werte | auswerten / abbrechen |
  | `Return`, `Escape` | Fehler | schliessen |
  | `Return` / `Escape` | New | verwerfen und neu / Graph behalten |
  | `j k ↑↓` | Examples | Zeile hell machen, gehalten wiederholt, an den Enden Halt |
  | `Return` / `Escape` | Examples | laden / schliessen |

  - **`Context.modal`** ist `crate::ModalKind`, das `sync_modal_ui` schon hatte — kein zweites
    Enum. Alle Editor-Prädikate stehen auf `editor()` (= kein Modal), also sind unter einem Dialog
    nur dessen Zeilen lebendig, im Panel wie im Dispatch. **Eine Ausnahme:** `Ctrl+drag` (neues
    Prädikat `orbiting`), weil `camera::orbit_input` für kein Modal beiseitetritt — die Zeile
    verschwinden zu lassen, während die Geste weiter geht, wäre wieder Drift.
  - `handle_modal_keys` fragt `resolve` pro Nachricht wie die anderen Systeme. Taste und Knopf
    rufen dieselbe Funktion: `submit_input_values`, `discard_graph`, `load_example` (die letzten
    zwei neu, herausgezogen aus `handle_confirm_new_button` / `handle_example_option`).
  - **Examples hat jetzt eine helle Zeile:** `EvalPhase::ExamplesPrompt { lit }`, öffnet auf der
    ersten. `sync_example_lit` schreibt `HoverFill`/`HoverInk` der Zeilen um, nach dem Muster von
    `menu_row_look`. Die Maus bewegt `lit` nicht; ein Klick lädt weiter die geklickte Zeile.
  - **Das Panel bleibt unter einem Dialog stehen.** Es trug `EditorChrome` und ging mit jedem Modal
    weg; jetzt schreibt `sync_which_key_frame` seine `display` (nur Screenshot-Modus blendet aus)
    und hebt es über den Backdrop (`GlobalZIndex` 51 statt 10). Die Überschrift nennt den Dialog
    (`keymap::place`). Unter einem Dialog steht in der Maus-Spalte eine Zeile „Click — press the
    button, field or row".
  - `Return` auf New und Examples verlangt `!read_only`, wie die Knöpfe. Erreichbar ist das nicht
    (der Wechsel nach `Explore` schliesst die Dialoge), aber die Zeile soll nicht mehr versprechen
    als der Knopf.
  - README: Abschnitt „Dialogs" aus den Zeilen, die handgeschriebene Tabelle ist weg.

  **Offen:** New und Examples *öffnen* geht weiter nur mit der Maus (Knöpfe oben). Nach §24 nicht
  verlangt; falls Anhang B das braucht, wäre es eine NORMAL-Zeile pro Knopf.

  **Gefunden am 2026-11-26** bei §10. Die Tabelle in `src/keymap.rs` kennt nur Orte im Graphen
  (`Context`), keine Modals. Was ein Modal mit der Tastatur macht, steht deshalb neben ihr:

  - **Werte-Modal und Fehler-Modal** gehen seit §10 per Tastatur (`handle_modal_keys`: `Tab`,
    `Return`, `Escape`), aber ausserhalb von `BINDINGS`. Der README führt sie in einer eigenen,
    handgeschriebenen Tabelle — genau die Drift, gegen die die Tabelle gebaut ist.
  - **„New"-Rückfrage und „Examples"-Liste** gehen nur mit der Maus: kein `Return`, kein `Escape`,
    keine Pfeile durch die Liste. Anhang B (*„every possible action of the editor"*) ist dort weiter
    unbelegt — sofern man die beiden zum Editor zählt und nicht zum Werkzeug fürs Aufnehmen.

  ### Zu tun

  - [x] Entscheiden, ob Modals in die Tabelle gehören. Vorschlag: `Context` bekommt ein Feld für das
        offene Modal (`None`, `Values`, `Error`, `ConfirmNew`, `Examples`), die Editor-Prädikate
        verlangen `None`, und `handle_modal_keys` fragt `resolve` wie die anderen Systeme. Dann
        kommen die Zeilen in die Leiste und der README wieder aus einer Quelle.
        → So umgesetzt, siehe oben.
  - [x] „New": `Return` bestätigt, `Escape` bricht ab.
  - [x] „Examples": `↑`/`↓` (oder `j`/`k`) durch die Liste, `Return` lädt, `Escape` schliesst.
        → beides: `j k` und die Pfeile.
  - [x] Danach die handgeschriebene Modal-Tabelle im README durch die extrahierte ersetzen.

---

## 25. Zwei neue Examples für Kap. 3/4: Gruppenbuchung und die Rechnung mit zwei Zimmerkategorien

**Angelegt am 2026-11-30.** [!] HEBT EINE ENTSCHEIDUNG AUS §23 AUF: dort steht
„3.17–3.21 und 4.4 verwenden H3 → Ja". Neu entschieden (Autor, 30.11.): das
Demoprogramm wird erst in Kap. 5 erklärt; in Kap. 3 gezeigt, verlangt es eine
Caption, die nicht sagen kann, was der Ausdruck tut. Und für die Projektion
passt seine Form nicht — sie braucht viele parallele Spuren in X.
Das Argument aus `contextual-clipping.tex` („ein eigens gebautes Beispiel wäre
ein Ausdruck FÜR DIE VORFÜHRUNG") bleibt respektiert: beide neuen Programme sind
die Hotelrechnung aus §3.1, einmal schon als Abb. 3.2 eingeführt (I), einmal in
einem Halbsatz erklärbar (J).

Knotenzahlen und Laufergebnisse unten sind von Hand gerechnet, nicht im
Prototyp gelaufen — die Tests sind die Kontrolle.

### I — die Rechnung mit zwei Zimmerkategorien (`fig:example-dag-if`, Abb. 3.2, jetzt in 3D)

    match isPremium { true => nights * 70, false => nights * 50 } + nights * guests * 3

- Inputs: `isPremium : Bool`, `nights : Integer`, `guests : Integer`.
- Jeder Zweig: `BranchInput` (liest nichts), `Tunnel nights : Integer`,
  `Constant 70` bzw. `50`, `*`, `Output`. Die Tunnel sind Pflicht, weil die
  Zweige `nights` aus dem umgebenden Graphen lesen — genau das Bild von Abb. 3.2.
- Ausserhalb: `nights * guests`, `Constant 3`, `* 3`, `+`, Output.
- **19 Knoten** (3 Input, 1 Match, 2×5 im Zweig, 3 Steuer, 1 `+`, 1 Output).
- Lauf zum Test: `isPremium = true, nights = 4, guests = 2` → `4*70 + 4*2*3 = 304`.
- Für: `fig:contextual-clipping` (3.21). Ebenen: oberste → `Match`-Volumen → Zweig.
  Caret im `Match`-Volumen (mittlere Ebene): nach aussen verblasst die oberste
  Ebene, nach innen füllen sich die Zweigwände.
  **[!] ZU PRÜFEN, BEVOR GEBAUT WIRD:** ob der Caret im `Match`-Volumen selbst
  stehen kann (zwischen den Mustern) und `lod.rs` das als eigenen Scope zählt
  (seit `e925b1d` ist das `Match`-Volumen eine Wand). Wenn nicht, hat I keine
  mittlere Ebene mit Inhalt nach innen, und die Frage geht an den Autor zurück —
  nicht eigenmächtig auf H3 ausweichen.

### J — die Gruppenbuchung, vier Zimmer

    nights * ( match p1 {true => 70, false => 50} + match p2 {…}
             + match p3 {…} + match p4 {…} )
    + nights * (g1 + g2 + g3 + g4) * 3

- Inputs (9): `nights : Integer`, `p1`..`p4 : Bool`, `g1`..`g4 : Integer`.
- Vier `Match` auf `pN`, jeder mit `true`/`false`, jeder Zweig `Constant 70`/`50`
  → `Output` (Muster wie `build_rate_branch`; BranchInput liest nichts). Der
  Ausgang ist `70 | 50` und passt als Subtyp in `+` (wie `n6 → f1` im Demo).
- Summen als **balancierte Bäume** `(a + b) + (c + d)`, nicht als Kette: das
  hält Z kurz und die vier Spuren parallel.
- **49 Knoten**: 9 Input, 4 Match, 8 BranchInput, 8 + 1 Constant, 9 Output
  (8 Zweige + oben), 10 FuncCall (3 `+` Preise, `nights *`, 3 `+` Gäste,
  `nights *`, `* 3`, `+`).
- Lauf zum Test: `nights = 3`, `p = true, false, false, true`, `g = 2, 1, 2, 3`
  → `3 * 240 + 3 * 8 * 3 = 720 + 72 = 792`.
- `nights` hat zwei Abnehmer — der DAG bleibt sichtbar, eine Kante, keine Kopie.
- Zu gross? Drei Zimmer statt vier: 37 Knoten, X schrumpft auf etwa 15.

**Layoutziel, und es ist der Grund für das Beispiel:** grob **X ≈ 20, Z ≈ 20,
Y = 2** (die zwei Zweigebenen je `Match`). Die vier Zimmer sind vier
**parallele Spuren entlang Z auf verschiedenem X**, mit Leerspalten dazwischen
(`open_column`) — an genau solchen Kanten wird die Konvergenz am Bildrand
sichtbar. Die vier `Match` stehen nebeneinander in X auf gleicher Z.
Regeln aus §23 gelten: Input-Reihenfolge nach Lage der Erzeuger, keine
Kreuzung am Knoten. Wo sich eine Kreuzung im Projektionsbild nicht vermeiden
lässt, ist sie willkommen: sie ist das Motiv für 3.20 und 4.4.

Für: `fig:projection-default` (3.18), `fig:camera-query` (3.19, derselbe Ausdruck,
Explore-Mode), `fig:crossing-depth-cue` (3.20, eine Kreuzung daraus in
Nahaufnahme), `fig:implementation-depthcue` (4.4, dieselbe Stelle, F9).

### Zu tun

- [ ] I bauen, mit Test (Knotenzahl 19, Lauf → 304), vorher die Caret-Frage oben.
- [ ] J bauen, mit Test (Knotenzahl 49, Lauf → 792, keine Lint-Fehler).
- [ ] `CATALOGUE`: Einträge I und J; aus H3 („Demo: finished") die Figuren 3.18,
      3.19, 3.20, 3.21 und 4.4 **herausnehmen**, ebenso 3.17 `fig:caret-modes`
      (aufgenommen am 30.11. auf einem leeren Ausdruck aus „New", siehe dessen
      Kopf in der Arbeit). H3 behält 5.8 und 5.9.
- [ ] Kopfkommentar von `CATALOGUE` („Chapter 3 and 4 take the finished demo
      program as well …") an die neue Entscheidung anpassen.
- [ ] In §23 die Zeile „Entscheiden: ob 3.17–3.21 und 4.4 H3 verwenden" auf §25
      verweisen lassen, nicht löschen.
- [ ] Nebenbei: `README.md:156` sagt noch `Sink` statt `Output`.

**Nicht Teil dieses Tasks** (macht die Thesis-Session): die Captions von 3.18
und 3.21 nennen dann, was der Ausdruck rechnet; der Kopf von
`contextual-clipping.tex` (Anforderung (3)) wird umgeschrieben.

## 26. ~~String- und Char-Literale werden ohne Anführungszeichen beschriftet~~ — erledigt im Prototyp

  **Erledigt am 2026-12-01** (`f43ddab`). Gequotet wird an drei Stellen:
  `EValue`'s `Display` (gelbe Ergebnis-Labels), `infer::EType::to_string`
  (Lint-Meldungen, Typspalte im Vorschlags-Popup) und das Strand-Label in
  `render::build_anchor_strands` über die neue `infer::spell_literal`. Die
  Vermutung unten stimmte nicht ganz: die Labels an Kanten und Ankern kommen
  nicht aus `infer::EType::to_string`, sondern roh aus `render::leaf_value_text`;
  das bleibt roh, weil `leaf_is_drawn_as_line` nur nach `is_some()` fragt.
  Keiner der unten genannten Aufrufer parst den Text zurück oder vergleicht ihn.
  Dazu (`590345f`): im Demo steht die Konstante `"not a number"` jetzt auf
  z = 2 im `None`-Zweig statt auf z = 1.
  **Offen:** die Neuaufnahmen unten.

**Angelegt am 2026-12-01** aus dem Kap.-5-Audit der Thesis-Session; Entscheidung
des Autors: Prototyp fixen und neu aufnehmen. Die Arbeit sagt in §3.2.3
(`03:282`): *„string literals in double quotes and character literals in single
quotes"*. Der Prototyp tut das nur in `model::r#type::EType` (`Display`, setzt
`"…"` bzw. `'…'`). An zwei anderen Stellen fehlen die Zeichen:

- `eval.rs:827`, `impl Display for EValue`: `EValue::String(value) =>
  write!(f, "{}", value)`, ebenso `Char`. Daraus kommen die gelben
  Ergebnis-Labels (`main.rs:7130`, `main.rs:7218`) — in Kap. 5 steht
  `nights = "3"` deshalb als gelbe `3` da und liest sich wie die `Integer` 3.
- `infer.rs:38`, `impl ToString for infer::EType`: `EType::String(value) =>
  value.clone().unwrap_or(…)`, ebenso `Char`. Daraus kommen (vermutlich) die
  Labels abgeleiteter Literaltypen an Kanten und Ankern — die Konstante
  `"not a number"` ist in den Aufnahmen ohne Anführungszeichen beschriftet.

[!] VOR DEM AENDERN PRUEFEN, wer `to_string()` dieser zwei Typen ausser der
Beschriftung liest: `lint.rs:394`, `lint.rs:689`, `main.rs:1284`, `main.rs:4699`,
`main.rs:4768` und `EValue::parse` / `literal_type` (`eval.rs:860`, `:881ff`)
— wenn ein Wert als Text zurueckgeparst oder verglichen wird, bricht ein Quote
dort die Logik. Im Zweifel eine eigene `fn label()` einfuehren und nur die
Beschriftung umstellen. `none`, `true`, `false` und Zahlen bleiben unquotiert.

### Neu aufzunehmen, sobald der Fix steht

Alle Aufnahmen, in denen ein String- oder Char-Literal beschriftet ist:
- Kap. 5: `demo-fix-constant-d`, `demo-fix-edge-a/b/c` (Label der Konstante),
  `demo-steps-a`, `demo-steps-b` (gelbe `3` an `nights`, Kante `3`),
  `demo-runs-happy`, `demo-runs-sad`.
- Kap. 3: `nodekind-match` (`"not a number"` zweimal), `eval-match-1` und
  `eval-match-integer` (Eingabe `"1"` bzw. `"3"`).
- Zu pruefen: `demo-fix-pattern-*` und `demo-walk-*` (dort vermutlich kein
  String-Literal), `eval-step*` der Hotelrechnung (nur Zahlen).
Die Rechtecke stehen in `../bsc-thesis/figures/screenshots/crops.tsv`; bei
gleicher Kamera bleiben sie gueltig.

**[!] 2026-12-01, an den Bildern geprüft (Thesis-Session):** die Liste oben
stimmt, mit zwei Ergänzungen. `demo-fix-constant-a` muss ebenfalls neu, weil
der Caret dort jetzt auf z = 2 des `None`-Zweigs steht (`590345f`).
`demo-steps-c/d` zeigen kein String-Literal und auch den `None`-Zweig nicht,
sollen aber im selben Lauf wie (a)/(b) neu, damit Anhang B einen einzigen
Commit für alle Aufnahmen nennen kann. Ergebnis der „Zu prüfen"-Zeile:
`demo-fix-pattern-*`, `demo-walk-*`, `demo-program`, `demo-clipping` und
`eval-step*` bleiben, weil sie kein String- oder Char-Literal zeigen. Das gilt
auch für `demo-fix-constant-b/c`: Das ist nur die Completion-Liste, und dort
ist `"not a number"` schon gequotet.
Vor `nodekind-match` und `eval-match-*` erst §27 erledigen.

## 27. Example C und G vor der Neuaufnahme aus §26 anpassen

**Angelegt am 2026-12-01** auf Entscheidung des Autors (Thesis-Session). Beide
Programme werden für §26 ohnehin neu aufgenommen, deshalb jetzt.

### C — `fig:notation-nodekinds-match`: die Konstante `"not a number"` auf z = 2

`590345f` hat nur das Demo geändert (`edit_constant`). Example C setzt die
Konstante im `None`-Zweig weiter auf `IVec3::new(0, 0, 1)` (`example.rs:530`),
also direkt hinter den `BranchInput`. Ihr Label liegt deshalb auf dem `n` am
Eingang des Zweigs. Das ist Mangel (3) im Kopf von
`../bsc-thesis/figures/notation-nodekinds-match.tex`.
- `IVec3::new(0, 0, 1)` → `IVec3::new(0, 0, 2)`, wie im Demo.
- Prüfen, ob der Zweig dadurch länger wird und das Volumen des `Match` nach
  rechts wächst. Wenn ja, wird das Rechteck für `nodekind-match.png` in
  `crops.tsv` breiter: die ganze Szene war schon 1722 px, der Ausschnitt
  1223 px.
- Die Mängel (1), (2) und (4) aus demselben Kopf sind nicht Teil dieses Tasks.

### G — `fig:example-eval-match`: der `None`-Arm antwortet mit `"not a number"` statt `0`

`eval_match` (`example.rs:648`) lässt den `None`-Arm mit `0` antworten. Das
widerspricht einer stehenden Entscheidung der Arbeit: Der sad path antwortet
mit einer Meldung, nicht mit einem neutral aussehenden Wert. Eine `0` lässt
„kein Wert" und „ein Wert von null" gleich aussehen. Kap. 5 und
`fig:example-nodekinds-match` antworten deshalb mit `"not a number"`.
- `answer_with` (`example.rs:1215`) legt `TypeChoice::Int` fest und nimmt kein
  String-Literal. Entweder einen Typ-Parameter ergänzen oder den `None`-Arm
  direkt mit `s.constant(..., TypeChoice::String, "not a number")`
  bauen — dann auch auf z = 2, aus demselben Grund wie bei C.
- Den Test `eval_match_takes_the_first_arm_that_fits` anpassen: `example.rs:1492`
  erwartet `EValue::Int(0)` für die Eingabe `"x"`.
- Den Doc-Kommentar von `eval_match` anpassen („the `None` arm 0").
- Der Ausgangstyp des `Match` wird damit `Integer | "not a number"`, also zwei
  Zellen am Ausgangsanker und am obersten `Output`. Wenn das Bild dadurch höher
  wird, ändert sich das gemeinsame Rechteck der zwei `eval-match`-Aufnahmen in
  `crops.tsv` (jetzt 1464 × 316 px).
- Die Thesis-Seite (Kopf von `example-eval-match.tex`, Zeile in `crops.tsv`)
  zieht die Thesis-Session nach der Aufnahme nach.


## 28. ~~Der Kameramodus heißt in der Oberfläche `Edit`, in der Arbeit `bound mode`~~ — erledigt im Prototyp

**Erledigt am 2026-12-02** (`89b21a6`). Das Menü zeigt `Camera: Bound` /
`Camera: Explore`, die Variante heißt `CameraEntry::Bound`, der Doc-Kommentar
von `CameraEntry` ist mitgezogen. Sonst nennt keine Stelle im Repo den
Kameramodus `Edit`.

**Angelegt am 2026-12-02** auf Entscheidung des Autors (Thesis-Session). Die
Arbeit bleibt bei `bound mode`, der Prototyp zieht nach.

§3.2.7 der Arbeit nennt die zwei Kameramodi `bound mode` und `explore mode`.
Der Prototyp zeigt im Kamera-Menü `Camera: Edit` / `Camera: Explore`. Intern
heißt der Modus schon `camera::CameraMode::Bound`; abweichend ist nur
`CameraEntry`.

**Warum nicht die Arbeit an `Edit` anpassen:** die Terminologie-Tabelle der
Arbeit lehnt `edit mode` ausdrücklich ab. Neben den drei Caret-Modi (`normal`,
`insert`, `evaluate`) wäre es ein vierter Modusname, und `edit` verspricht ein
Bearbeiten, das ein Kameramodus nicht leistet.

- `src/main.rs:3033`: das Label `"Edit"` → `"Bound"`.
- Die Variante `CameraEntry::Edit` → `CameraEntry::Bound` (`main.rs:3029`,
  `:3040`, `:3070`) und den Doc-Kommentar von `CameraEntry` („`Edit` keeps the
  camera on the caret…") mitziehen, damit Code und Label nicht auseinanderlaufen.
- Kein Screenshot betroffen: die Kamera-Schaltfläche steht in keiner gedruckten
  Abbildung (geprüft 2026-12-02; die einzige UI-Aufnahme ist
  `demo-walk-report.png`, Problems-Panel und Run-Controls).
