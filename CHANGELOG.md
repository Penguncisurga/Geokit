# Changelog

All notable changes to `geokit` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- **InSAR LOS to Vertical and Point Validation (`geokit insar los-to-vertical | validate-points`)**: Two ArcGIS Pro tools for InSAR products such as MintPy or HyP3 velocity and displacement rasters. `los-to-vertical` writes vertical = sign x `--scale` x LOS / cos(incidence) on the LOS grid, positive up. `--los-positive toward|away` is required, because products differ (MintPy and HyP3 `los_disp` count motion toward the satellite as positive). The incidence comes from exactly one of `--incidence` (a raster in degrees), `--incidence-deg` (one angle for the scene) or `--lv-theta` (the HyP3 look-vector elevation in radians from the horizontal, incidence = 90 deg - lv_theta). An incidence raster outside 0-90 deg, an lv_theta raster outside 0-pi/2 (likely degrees) and a raster in another CRS are refused; the result reports the incidence range used. The conversion assumes the ground moves vertically only, and the note says so. `validate-points` takes the median of the valid cells in a `--window` x `--window` block (odd, default 3) around each point of `--points`, beside its `--ref-field` value, and writes one CSV row per point (`raster_median`, `valid_cells`, `difference` = raster - reference); points off the raster or with no valid cell are listed and left out of the metrics. GeoKit computes bias, MAE, RMSE and Pearson r (from 3 points). Reference values must use the raster's unit, sign convention, period and reference frame. MCP: new tool `geokit_insar`; `incidence` and `lv_theta` are checked against `GEOKIT_WORKSPACE_ROOT`.
- **Zonal Coverage and Percentiles (`geokit raster zonal-stats --coverage --percentiles`)**: `--coverage` adds `ZONE_CELLS`, the cells of each zone on the value raster's grid whether they hold a value or not, and `COVER_PCT` = COUNT / ZONE_CELLS x 100, so a zone mostly made of NoData (for example InSAR decorrelation) shows. `--percentiles 5,50,95` adds `PCT5`, `PCT50`, `PCT95` (ArcGIS Pro `percentile_values`, values 0-100). Both need ArcGIS Pro; ArcMap and GDAL refuse them. MCP: `geokit_raster` `zonal-stats` gains `coverage` and `percentiles`.
- **Weighted Overlay from a Config (`geokit model overlay`)**: Scores criteria by their own tables, sums them with weights and classes the result, on ArcGIS Pro (hazard spec v3.1 §4, PR 2a). A TOML config names the grid raster (cell size, extent and CRS, projected in metres), each criterion (a raster, or polygons with `field`), its score table and the final classes. A score table holds ranges (`min`/`max`) or exact values (`value`, numbers or text); ranges are `min <= x < max`, the top range of each table also includes its max, ranges may not overlap and only the ends may be open. Every criterion needs `score_source`; weights come per criterion with `weight_source`, or from the JSON of `geokit model ahp --json` (`[weights] ahp = ...`, matched by criterion name; an inconsistent AHP result is refused). Weights must be above 0 and sum to 1 within 0.001, and are never rescaled. Classes run from lightest to heaviest, each ending at the next class's min; only the top class takes a max, which it includes. A value that no score table covers, or a weighted score outside every class, stops the run with the values and their cell counts, and nothing is written; GeoKit does not fill them in. A cell with NoData in any criterion is NoData in the result, and weights are not redistributed. Raster criteria are read at the nearest grid cell, polygons and zones by cell centre; polygons that overlap on a cell centre are refused, and GeoJSON must be converted first. The weighted sum is rounded to 9 decimals before classing, so binary rounding cannot move a cell across a class boundary. Outputs in the `--out` folder: `overlay_score.tif`, `overlay_class.tif` (class names in its attribute table, field `KELAS`) and `overlay.csv`/`.md`/`.json` with area per class, NoData per criterion, every weight, score table and source; `--zones` with `--zone-field` adds area per class per zone. Config paths are relative to the config file, and all of them, and every target, are checked against Safe Mode and `GEOKIT_WORKSPACE_ROOT` before ArcGIS starts. MCP: `geokit_model` action `overlay` with `config`, `out`, `zones`, `zone_field`.
- **`geokit model validate` on ArcGIS Pro: Raster Class Maps, Polygon Inventories, Study Area and Score Curve**: A class map can now be an integer class raster; the cell value is the class, or the text of `--class-field` in its attribute table, and a value missing from `--class-order` is refused. The inventory can be polygons: `--inventory-mode area` (default) counts the event area in each class (Chung & Fabbri 2003, pp. 452, 455-456), `--inventory-mode centroid` one event per polygon at its centroid; overlapping events are dissolved first, so shared area counts once. `--inventory-where` filters the inventory with SQL, for example the source zone of landslide polygons; the report states the filter, or that every feature was used. `--aoi` limits areas and events to a study area; events outside it are listed apart. `--score` adds a curve on a continuous score raster: every distinct score value is one step (no bins), ranked from the end `--expect` points at, counted where the class map has a class, with its own AUC. On a raster class map, events on NoData cells are listed apart; event polygons, `--aoi` and `--score` cells count by cell centre, and the report says so; on a polygon class map, areas are planar and event area is the exact overlap, and class polygons that overlap are refused in area mode. These cases run through ArcGIS Pro (the runner only measures; ratios, curves and the report are computed as before); a polygon class map with event points and none of these flags still runs natively. All inputs must share one projected metric CRS. Report targets are checked against Safe Mode before ArcGIS starts. MCP: `geokit_model` `validate` gains `inventory_where`, `inventory_mode`, `aoi` and `score`, and `class_field` is optional for rasters; `score` is checked against `GEOKIT_WORKSPACE_ROOT`.
- **Hazard Map Validation Against Event Points (`geokit model validate`)**: Checks a class map (polygons with a class field, e.g. landslide hazard Low/Medium/High) against an event inventory (points), natively, without ArcGIS. `--class-order` lists the classes from lightest to heaviest and `--expect high|low` says which end should hold the events. For each class it gives area, events, density and the ratio of effectiveness, the share of events over the share of area (Chung & Fabbri 2003, eq. 1, p. 456), which is the frequency ratio of Lee & Pradhan (2007, p. 35; checked against their Table 2). The authors' thresholds (significant above 3 or below 0.2, preferably above 6 or below 0.1) are shown labelled as the authors' experience, not a standard. The cumulative curve runs from the heaviest class and its area is computed by trapezoids, with the whole square as 1 (Lee & Pradhan 2007, p. 40); a random map gives 0.5, and no AUC quality thresholds are given, because neither source gives one. `--inventory-use none|fitted` is required: events not used to build the map give a prediction-rate curve, events used give a success-rate curve, a goodness of fit only (Chung & Fabbri 2003, pp. 460, 467-468). Map and inventory must share one projected metric CRS; a polygon class missing from `--class-order` is refused; events outside every class, or inside overlapping polygons, are counted apart and listed (`--id-field` names them). Reports: `--out` folder (`validate.csv`, `.md`, `.json`) or one file, under Safe Mode. MCP: `geokit_model` action `validate`.
- **Areal Rainfall from Station Records (`geokit hydro rainfall`)**: Mean rainfall of a catchment from a station CSV (a date column and one column per station, named by the station ID from `--id-field`), rain gauge points and the catchment polygon, all in the same projected metric CRS. Thiessen weights follow the NWS grid-point count (NWSRFS User Manual II.6-CALB-MAP, 2005, pp. -4 to -5): grid points at `--cell` metres over the catchment, each point inside goes to its nearest station, weight = its share of the points; a station outside the catchment can still get a weight. `--cell` is required, as no source gives a spacing; the report repeats the count at half the cell and gives the largest weight change, so a too-coarse grid shows. Without `--fill`, a row where a station with a weight is missing has no areal value and is listed. `--fill nws-quadrant` estimates the missing value from the closest station with data in each quadrant, weight 1/d² (NWS pp. -2 to -3, quadrant-line rule included); `--characteristic-field` scales it by the station characteristic ratio. Following WMO-No. 168 §9.7.2, every estimate is flagged and listed with its reference stations (`rainfall_filled.csv`), and the input is not changed. The NWS variant that uses ΣPW alone for two adjacent quadrants is not offered, because its result depends on the distance unit, which the source does not state; normal ratio is not offered until its primary source is read. `--na` names extra codes that mean missing. Checked against the NWS worked examples (1.538, 2.27 and 3.03 in). Reports: `--out` folder (areal series, weights, filled values, Markdown, JSON) or one .csv/.md/.json file. MCP: `geokit_hydro` action `rainfall`.

### Security
- **PostGIS Password No Longer on the Command Line; `--where` Limited to One Filter (audit S9)**: `geokit db push | pull | tables` passed the database password inside the `PG:` connection string to `ogr2ogr` and `ogrinfo`, where any user of the machine could read it in the process list. The password is now taken out of the connection string and given to GDAL only through the `PGPASSWORD` variable of that child process. User name, password and database name in a `postgresql://` URI are now percent-decoded (`p%40ss` is `p@ss`), and the redacted DSN shown in messages no longer leaks the tail of a password that contains an unencoded `@`. `db pull --where` now refuses `;`, `--` and `/*`, which could start a second SQL statement or comment out the rest; a filter that needs one of them inside a quoted value is refused too.
- **Overwrite Through MCP Needs the Operator; Pipeline Steps Checked (audit S7, S10)**: An agent connected over MCP could ask for `overwrite: true` on any tool, and `geokit db push` turned `--overwrite` into dropping and recreating an existing table. Now `db push` drops a table only with an explicit `--mode overwrite`; `--overwrite` alone leaves the default `fail` in place. Under MCP, both `--overwrite` and `db push --mode overwrite` are refused unless the operator starts the MCP server with `GEOKIT_MCP_ALLOW_OVERWRITE=1`, and the server no longer passes its own `GEOKIT_OVERWRITE` to the commands it runs. The CLI is otherwise unaffected. `geokit pipeline run` now checks every step before running any, also with `--dry-run`: a step may not set `--propy` or run `update`, `mcp`, `daemon` or `pipeline`. A `--propy` given to `pipeline run` itself now reaches every step; before, steps ignored it.
- **Bridge and Daemon Ports Bound Exclusively (audit S8)**: The ArcGIS Pro bridge, the ArcMap add-in bridge and the `arcpy` / `arcmap` daemons opened their local port with `SO_REUSEADDR`, which on Windows let another program of the same user bind the same port and receive GeoKit's requests. They now bind with `SO_EXCLUSIVEADDRUSE`, so a second bind is refused. Restarting a bridge still binds the port again at once.

### Fixed
- **`geokit hydro flood-inundation` Floods Only Land Joined to the Sea; `--sea` Required (audit T10)**: The bathtub model flooded every cell at or below the water level, so inland hollows behind higher ground were counted as rob flooding, and the report did not say so. A new required `--sea` (a polygon of the sea, the shoreline or water points) is rasterised on the DEM grid; for each level only cells at or below it that are joined to the sea through 8 neighbours flood, and sea cells count even where the DEM is NoData offshore. A sea that does not overlap the DEM is refused. **Breaking:** a command without `--sea` is now refused. Errors while making polygons or depth statistics are no longer swallowed: the command stops with the error. A level with no connected cell gives an area of 0 with a note. The area comes from the flooded cells (projected DEM) or the polygons (geographic DEM); the reports name the method and the sea and add a `flooded_cells` column. All outputs are checked against Safe Mode before anything is written. ArcGIS Pro and ArcMap runners; the MCP tool takes `sea`.
- **Exposure Loss No Longer Assumes a Damage Ratio (`geokit gp exposure`)**: A hazard class missing from `--damage-ratios` was given a ratio of 1.0 without a word, so with `Tinggi=0.8` alone the Sedang and Rendah zones were counted as a total loss, higher than Tinggi; without `--damage-ratios` every class was a total loss. Now, when `--damage-ratios` is given, every class of the hazard layer must be listed, and a feature with an empty class is refused; the check runs before any output is written and names the missing classes. Ratios for classes that are not in the layer are listed in the report. Without `--damage-ratios` no loss is estimated: the new `EXP_VALUE` field and `total_exp_value` give the value of the exposed assets (from `--value-field` or `--unit-value`), `total_est_loss` is `null`, and the report says why. `DMG_RATIO` and `EST_LOSS` are written only with `--damage-ratios`, because a shapefile cannot store an empty number and would show 0. Reports gain an Exposed Value column and the notes. ArcGIS Pro and ArcMap runners alike.
- **`geokit live save --out` Keeps Safe Mode**: Saving a project copy replaced an existing file without `--overwrite`; it is now refused unless `--overwrite` is given. ArcGIS Pro accepts only a `.aprx` copy and ArcMap only a `.mxd` copy; before, Pro reported success for a `.mxd` path and wrote nothing. Both now check that the copy exists after saving. `live save` without `--out`, which saves the open project, is unchanged.
- **`geokit live definition-query` Refuses a Bad Clause**: A where clause naming a field the layer does not have was applied and reported as `ok`, leaving the layer broken (`feature_count: -1`). The clause is now tried on the layer's data source first; a clause that fails is refused with the database error and the layer keeps its previous query. Because the check reads the data source, a clause on a field that only exists through a join is refused too. An empty clause still clears the query. ArcGIS Pro bridge and ArcMap add-in.
- **`geokit live tool-usage` Refuses an Unknown Tool**: `arcpy.Usage` answers an unknown tool name with a "not found" text instead of an error, so the command reported `ok` and exited 0. The name is now checked against `arcpy.ListTools` first. ArcGIS Pro bridge and ArcMap add-in.
- **`geokit live style` Point Size and Marker in ArcGIS Pro**: Without `--field`, the Pro bridge sized every symbol with `--width`, which the CLI always sends (1.4), so points were always 1.4 pt; `--marker` was not read and the outline was ignored. Now, in every mode, lines take `--width`, points take `--marker` (circle, square, diamond, cross, x, from the ArcGIS 2D style) and `--size`, and points and polygons take `--outline-width` and `--outline-color`, as in ArcMap. Polygons styled without `--field` are now borderless unless `--outline-width` is given, the same as the per-class modes. An unknown marker is refused. The geometry type is read from the layer's data source, which also works on the bridge's worker thread.
- **`geokit live add` Refuses GeoJSON in ArcGIS Pro with a Clear Message**: ArcGIS Pro cannot add a `.geojson` file to a map, and failed with "Possible credentials issue". The bridge now refuses it before calling Pro and says to convert it first (for example with `geokit gp convert`). This also applies to `add-manifest`.
- **Live Commands Find Layers by Exact Name Only (audit T8)**: Commands that take a layer name (`remove`, `style`, `zoom`, `layer-info`, `rename` and the others) used the first layer with that name, and when no name matched exactly, the first layer whose name contained it: `remove jalan` could remove `Jaringan_Jalan`. Now only an exact name (case ignored) or a group path such as `"Dasar/Batas"` (with `/` or `\`) is used. When two layers share the name, the command is refused and lists their group paths; when nothing matches exactly but some names contain the text, the error lists them. ArcGIS Pro bridge and ArcMap add-in.
- **`geokit live add --group` Puts the Layer on Top of the Group (audit T7)**: Adding to a group that already existed put the new layer at the bottom, so points could end up under polygons; `add-manifest` already put it on top. Both now add on top. ArcGIS Pro bridge and ArcMap add-in.
- **`geokit live group` Changes Nothing When a Layer Is Missing (audit T9)**: A missing layer name was reported as an error, but the group was still created and the other layers were moved. Every name is now checked first; if one is missing, nothing changes. ArcGIS Pro bridge and ArcMap add-in.

### Changed
- **GitHub Release Notes from the CHANGELOG**: The Release workflow now uses the tag's `## [x.y.z]` section of `CHANGELOG.md` as the release body, above GitHub's list of merged pull requests; before, the release page showed only that list. A tag whose version has no CHANGELOG section now fails in the pre-release checks, before anything is built (`.github/scripts/release_notes.py`).

## [3.2.0] - 2026-12-05

### Added
- **Criterion Rasters on a Reference Grid (`geokit raster distance | density | rasterize`)**: Three ArcGIS Pro tools that write a criterion GeoTIFF on the grid of `--ref` (cell size, extent, snap and CRS, which must be projected in metres), so it lines up with the other criteria of a weighted overlay; `--aoi` keeps only the cells whose centre is inside it. `distance` gives the planar Euclidean distance in metres from points, lines or polygons (`--max-distance` leaves farther cells NoData). `density` gives the kernel density of points or lines with `--radius` and `--kernel quartic` both required, as there is no default; ArcGIS Pro offers only the quartic kernel (Silverman 1986), so other kernels are refused; `--population-field` counts a feature that many times and `--area-unit km2|ha` sets the unit. `rasterize` places a numeric polygon attribute, such as BPS figures per village, by cell centre; a text field is refused. Each prints the cell count, minimum, mean and maximum (`--json` for the full result with the method note) and writes the raster only through the usual Safe Mode output checks. MCP: `geokit_raster` actions `distance`, `density`, `rasterize` with `reference`, `max_distance`, `radius`, `kernel`, `population_field`, `area_unit`.
- **USLE LS from DEM Flow Accumulation (`geokit hydro usle --dem <dem> --ls-method moore-burch|desmet-govers`)**: The raster mode can now take LS from the DEM's flow instead of a user-given slope length. ArcGIS Pro fills the DEM, routes it with D8 Flow Direction and Flow Accumulation, and takes slope and aspect from the filled DEM. `moore-burch` is Moore & Burch (1986), LS = (A_s / 22.13)^m (sin b / 0.0896)^n with A_s = flow accumulation x cell size and m = 0.4, n = 1.3 (`--ls-m`, `--ls-n`), the DEMNAS practice of JPPDAS 2024 (BPDASHL) and BRIN 2022; cells with no upstream cell get LS = 0. `desmet-govers` is the Desmet & Govers (1996) cell L with the contour width factor |sin a| + |cos a| and the McCool et al. S (1987, split at 9 %) and m (1989), with `--rill-ratio low|moderate|high` for the beta multiplier (0.5 / 1 / 2); flat cells take a width factor of 1. Both methods are computed: A uses the chosen one and the report adds an `ls_comparison` section with the minimum, mean and maximum LS of each and the number of flat cells. `--max-slope-length <m>` caps the upstream flow (A_s at that length, A_in at that length x cell size; RUSLE2 allows 304.8 m); by default there is no cap, and the report says so. The DEM is filled first, as JPPDAS 2024 does; the report gives the area Fill raised and its largest rise, and `--no-fill` routes the DEM as given, for closed basins such as lake catchments, where Fill flattens the lower slopes (on Telaga Merdada it raised 40 % of the catchment by up to 20 m). An integer DEM gets a note: tied neighbours give slope 0 and so LS = 0 by Moore & Burch; GeoKit does not alter the DEM. The formulas are evaluated in 64-bit floating point and are checked against the catalog golden cases in Rust and Python. Cells must be square. `--ls-method p32` (the default) keeps the P.32/2009 method with `--slope-length`. MCP: `geokit_hydro` gains `ls_method`, `ls_m`, `ls_n`, `rill_ratio`, `max_slope_length`, `no_fill`.
- **Restart Button in the ArcGIS Pro Bridge Toolbox**: `GeoKit_Live_Bridge.pyt` gains `Restart GeoKit Live Bridge`, between Start and Stop. It stops the running bridge, reloads its code from disk and starts it again, which is what to run after `geokit live install-pro-bridge`. Start already did the same; the new tool says so by its name. After reinstalling, refresh the toolbox in the Catalog pane to see it.

### Fixed
- **Live UI on ArcGIS Pro: Selection, Labels, Symbology and Layer Names in Tools**: Found in a live test of the commands that had not been run on Pro. `geokit live clear-selection <layer>` with a misspelt layer name cleared the selection of every layer and reported success; it now fails with "Layer not found" (the ArcMap add-in reported success with nothing cleared and now fails the same way). Without a layer name it failed with ERROR 000840, because an empty name matched the map's first layer, a basemap; it now clears every feature layer and lists the ones it cleared and any it skipped. `geokit live labels` on Pro ignored `--font-size` and `--halo`; they now set the text height and a white 1.5 pt halo (the ArcMap add-in's size) on every label class, and `--halo false` removes the halo. `geokit live symbology` on Pro turned the layer's labels off and reset their text symbol and halo, as Apply Symbology From Layer does; the layer's label classes and their on/off state are now kept, as on ArcMap. `geokit live run-gp` and `live model-run` on Pro did not know the open map's layers: a layer name gave ERROR 000732, because requests run on a worker thread, where geoprocessing does not see the map. An argument that is exactly a layer's name (for `model-run`, a layer, table, feature, raster or dataset input) is now replaced by the layer's data source and listed in `layers_resolved`; a layer with a definition query or selected features is refused, because the tool would read every feature of its source, whereas ArcMap honours both. `run-gp` on Pro now also adds its new dataset outputs to the map, as it does on ArcMap (`added`, `not_added`); an output that existed before the run, such as the input Add Field returns, is not added again.

## [3.1.0] - 2026-12-04

### Added
- **BIG Map Accuracy Class in `geokit accuracy rmse` (PerBIG 6/2018)**: `--scale <N>` gives the horizontal and vertical accuracy class of a base map from its check points, by the thresholds of Peraturan BIG 6/2018, which amends Perka BIG 15/2014: CE90 within 0.3 / 0.6 / 0.9 mm x scale for Kelas 1 / 2 / 3, LE90 within 0.5 x contour interval, 1.5x and 2x that. A value on a threshold stays in that class. Only the 10 scales of Tabel 1 (1:1.000 to 1:1.000.000) are accepted; the contour interval is the Tabel 1 interval of that scale unless `--contour-interval` gives another. At 1:2.500, Kelas 3 CE90 is 2.25 m as Tabel 2 gives it (Tabel 1 prints 2,3). The JSON adds `big_standard`, `scale`, `contour_interval_m`, `ce90_class`, `le90_class` (null when no class is met) and the thresholds; when both CE90 and LE90 meet a class, `statement` holds the sentence Perka BIG 15/2014 p. 4 asks for on the map and its metadata. The regulation sets no minimum number of check points, so GeoKit gives no count warning. MCP: `geokit_accuracy` gains `scale` and `contour_interval`.
- **Geological Map Layout (`geokit live layout --template geologi --scale <n>`)**: An ArcGIS Pro layout after SNI 13-4691-1998 for the large scales (1:25.000, 1:50.000, 1:100.000, 1:250.000; butir 1.4): portrait 65 x 100 cm (butir 2.5.2; `--paper a4..a0` turns an A size upright), the 14 items of Gambar 7 measured off the figure, and the grid ("rangka jala") at the butir 2.7 interval (15", 30", 1', 1'), labelled every few lines (about 7.4 cm apart, a GeoKit choice). Item 5 (Uraian satuan) lists the classes of `--unit-layer`, item 6 (Simbol) every other layer; item 9 takes your own cross-section picture from `--section-image` (butir 2.6(4) requires one at these scales and its absence is warned about); item 11 draws the US/UG/UM diagram with `--declination`; item 13 holds the sheet name, compiler, year and the scale; item 8 is an inset from `--inset-layer`. Item titles are in Indonesian with the English translation in italics (butir 2.3; "CORRELATION MAP UNITS" is the SNI's wording, the other English titles are GeoKit's). Items GeoKit cannot compute (4 Korelasi satuan peta, 7, 12) are boxes marked "(diisi manual)". A map CRS other than UTM is warned about (butir 2.6(1)). Colours and symbols of the geology itself (Gambar 2-4) stay with the layers' symbology. At Gambar 7's proportions the map face is 49 cm wide, narrower than a 15' or 30' systematic sheet, so data larger than the face is shown by its centre with a warning. **Reinstall the Pro bridge** (it now also writes `geokit_pro_layout_geologi.py`). MCP: `geokit_live` `template: "geologi"` with `unit_layer`, `section_image`.
- **RBI and KLHK Layouts (`geokit live layout --template rbi|klhk --scale <n>`)**: Two ArcGIS Pro layouts built from the Indonesian standards. `rbi` follows SNI 6502.2/.3/.4:2010 (1:25.000, 1:50.000, 1:250.000) and SNI 19-6502.1-2000 (1:10.000, drawn on the 2010 Lampiran D layout, with a note saying so): the trimmed sheet size, UTM ticks and tick numbers at the SNI intervals, the blue geographic graticule at the SNI interval, the US/UG/UM north diagram with grid convergence computed at the map centre (`--declination` adds magnetic north), and the 16 panel items of Lampiran D. Items GeoKit cannot compute (Petunjuk Letak Peta and Diagram Lokasi without an inset layer, Keterangan Riwayat, the administrative boxes, the reading guides) are labelled boxes marked "(diisi manual)". The contour interval row appears only with `--contour-interval`, with a warning when it differs from the SNI value. The default title is "PETA RUPA BUMI", not the official series name, and no BIG logo is drawn. `klhk` follows Perdirjen PKTL P.6/PKTL/SETDIT/KUM.1/11/2017 (1:25.000, 1:50.000 and 1:100.000 on the 80 x 60 cm format, 1:250.000 on 90 x 51 cm, Tabel 3): map face and 16.5 cm panel 1 cm apart, the graticule at the interval of p. 11, letter and sheet numbers (`--letter-number`, `--sheet-number`), `--logo`, area (`--area-layer`, computed in WGS 84 / UTM with the decimals of p. 24), `--basis`, `--signature`, and with `--signature-parties` the 15 cm signature row under map and panel as Gambar 11 shows. Both use the official paper by default (`--paper sni`); `--paper a4..a0` scales the KLHK format proportionally (the map scale is then snapped to a standard scale, with a warning) or stretches the RBI layout. Margins and the panel item heights are GeoKit choices: the figures have no dimensions. Other scales are refused. Running it again replaces the `GeoKit RBI - <map>` / `GeoKit KLHK - <map>` layout and its inset maps. ArcGIS Pro only. **Reinstall the Pro bridge** (`geokit live install-pro-bridge`, which now also writes `geokit_pro_layout_sni.py` and `geokit_pro_layout_sni_specs.py`). MCP: `geokit_live` `template: "rbi"|"klhk"` with `scale`, `declination`, `contour_interval`, `letter_number`, `area_layer`, `basis`, `signature`, `signature_parties`; `paper` adds `sni`.
- **Layouts from Your ArcGIS Pro Templates (`geokit live layout --template esri --esri-name <name>`)**: Imports one of the layout templates that ship with your own ArcGIS Pro installation (`Resources\LayoutTemplates\en-US` and `Resources\ArcToolBox\Templates\ExportWebMapTemplates`, e.g. `Title Bar A4 Landscape`, `Summary A4 Portrait`, `Minimal A3 Landscape`, `A4 Portrait`) and points its map frame at the target map. GeoKit does not bundle these `.pagx` files: the Esri Master Agreement forbids redistributing Esri components, so they are read from the user's install, and an unknown name is refused with the list that install has. The layout is named `GeoKit Esri - <template> - <map>`; running it again replaces it. `--title` fills the template's title, `--author` and `--source` its `Author` and `Credits` elements where the template has them (the others are reported). The frame zooms to `--zoom-layer`, else to the current map view, else to the visible data layers, leaving basemaps out. The 12 `LayoutTemplates` bring their own online basemap maps: the one under the main frame is removed, and an overview frame (the `Summary` templates) keeps its basemap, centred on the main extent at the template's own scale ratio, with a warning that it needs an internet connection. The template's scale is not snapped to a standard scale. ArcGIS Pro only; an older Pro bridge that would ignore the template is detected. **Reinstall the Pro bridge** (`geokit live install-pro-bridge`, which now also writes `geokit_pro_layout_esri.py`). MCP: `geokit_live` `template: "esri"` with `esri_name`.
- **PerKaBIG Layout in ArcGIS Pro (`geokit live layout --template perkabig`)**: The 7-section PerKaBIG No. 3/2016 layout now builds in ArcGIS Pro too; before, the Pro bridge refused it and only the ArcMap add-in could make it. It creates a layout named `GeoKit PerKaBIG - <map>` for the active map with the same landscape page geometry as the ArcMap generator on A4/A3/A1/A0, plus A2 (`--paper a2`) and portrait (`--orientation portrait`: the map face on top at full width, the information panel below in three columns), which only the Pro generator makes; PerKaBIG 3/2016 itself sets A0 and A1 landscape only, so A4, A3, A2 and portrait are GeoKit additions. GeoKit refuses A2 or portrait when the running bridge is the ArcMap add-in, and says to reinstall the Pro bridge when its `geokit_pro_layout.py` is too old to make them. The main map frame is at the next standard scale (1:2.500, 1:5.000 and 1:10.000 from the regulation, then GeoKit's own steps), UTM grid, DMS graticule or both (`--grid-mode`), the big BIG "U" north arrow or a compass (`--north-style`), scale bar and scale text, PETUNJUK LETAK PETA and DIAGRAM LOKASI insets with a red box for the main map's extent (`--inset-petunjuk`, `--inset-layer`), projection block, publisher, edition, source and note, and the KETERANGAN legend without the layers named in `--hide-legend`. The frame zooms to `--zoom-layer`, else to the current map view, else to all layers. Running it again replaces the layout and its inset maps. The legend (label width, patches, gaps) and the scale bar (bar, marks, label fonts) grow with the paper, so A1 and A0 keep one readable legend column. A map that is not projected gets a DMS graticule instead of a UTM grid, with a warning; a projected map that is not UTM (e.g. Web Mercator) keeps its metric grid, labelled `Grid Proyeksi` instead of `Grid UTM`, with a warning that PerKaBIG uses UTM. An unknown paper is refused instead of drawn as A4. `--logo` is not supported in Pro yet and is reported as a warning. **Reinstall the Pro bridge** (`geokit live install-pro-bridge`, which now also writes `geokit_pro_layout.py`) and restart it in ArcGIS Pro.

### Changed
- **`geokit accuracy rmse` LE90 Uses 1.6499**: LE90 is now 1.6499 x RMSEz, as printed in Perka BIG 15/2014 p. 3 and p. 9 and used in its worked example (Tabel B4: 2.53); it was 1.6449, the factor on the p. 11 form and the 95% normal quantile. LE90 values are about 0.3% higher than before. The report notes the two printed factors.

### Fixed
- **Logo and Picture Placement on Pro Layouts**: a picture placed by the KLHK logo (and now the geological cross section) was positioned by its top-left corner, so it hung below or above its box; it is now anchored at its bottom-left corner and centred in the box.

## [3.0.0] - 2026-12-04

### Added
- **Run ModelBuilder Models and Script Tools from a Toolbox (`geokit gp model-info`, `gp model-run`, `live model-info`, `live model-run`)**: `model-info <toolbox> [tool]` lists the models and script tools of a `.atbx`, `.tbx` or `.pyt` with their parameters (name, data type, required/optional/derived, input/output, default, choices; `--json`). `model-run <toolbox> <tool> --param NAME=VALUE ...` runs one by parameter name: unknown, derived, repeated and missing required parameters are refused before anything runs, relative paths are made absolute, and an existing output is kept unless `--overwrite` is given. Works headless on ArcGIS Pro and ArcMap 10.x (`--engine arcmap`); `geokit live model-run` runs it inside the open ArcGIS Pro project and adds the outputs to the target map (`--map`, or `--no-add`). Importing a toolbox runs its Python, so over MCP (`geokit_gp` / `geokit_live` actions `model-info`, `model-run`, parameter `params`) agents may only use toolboxes the owner lists in `GEOKIT_MCP_TRUSTED_TOOLBOXES` (`;`-separated), unless `GEOKIT_MCP_ALLOW_RUN_GP=1`.
- **Q80/Q90 per Calendar Month in `geokit hydro water-balance` (SNI 6738:2015)**: Besides Q80/Q90 over the whole record (continuous mode, Pasal 6.1), the Mock report now ranks each calendar month across the years (discrete mode, Pasal 6.2): `dependable_by_month` in the JSON (month, years, `q80_m3s`, `q90_m3s`), a table in the Markdown report and a line in the terminal summary. Both use Weibull P = m/(n+1) with linear interpolation, checked against SNI 6738:2015 Lampiran A (Tabel A.1.1 data; Tabel A.2.1 and the normative m/(n+1) result for A.1.2). A note names the months with fewer than the 10 years SNI 6738:2015 Pasal 4.1a asks for; labels without a calendar month (e.g. `Bulan X`) skip the per-month table with a note. The provenance notes cite SNI 6738:2015 and that KP-01 (2013) uses half-monthly periods for irrigation.
- **Bridge Code Fingerprint in `geokit live ping` and `geokit doctor`**: The ArcMap add-in and the ArcGIS Pro bridge now report `bridge_fingerprint`, an FNV-1a 64-bit hash of their own file (CRLF read as LF), and the CLI compares it with the copy inside the binary. A bridge installed from another build or edited by hand was invisible when the version number was the same (it happened twice during live tests); now `ping` and `doctor` warn and say to reinstall and restart. `ping` JSON adds `bridge_code_differs`. Bridges from before this change report no fingerprint and are checked by version only. A Python check keeps the embedded `.esriaddin` identical to the repo's add-in source.
- **Choose the Map and Layout in ArcGIS Pro Live (`geokit live --map`, `--layout`)**: Every `geokit live` command can work on a map by its exact name (`--map Map3`, or `GEOKIT_LIVE_MAP`) instead of the active one; zoom and export open that map's view when another view is active. `--layout` (or `GEOKIT_LIVE_LAYOUT`) names the layout for `atlas`, `layout` and `export`. Before sending anything, GeoKit checks that the running bridge supports these options and that the names exist, so the ArcMap add-in or an older Pro bridge is refused instead of silently editing the active map. `ping` now also lists the layouts and the active view.
- **Create Maps and Layouts and Switch Views in ArcGIS Pro (`geokit live create-map`, `create-layout`, `activate`)**: `create-map --name` adds an empty map; `create-layout --name` adds a layout page (`--paper a4|a3|a2|a1|a0`, `--orientation landscape|portrait`, `--margin-mm`, default A4 landscape with 10 mm) with one map frame showing `--map` or the active map, zoomed to its layers. Existing names are refused. `--activate` opens the new view, and `activate --name` opens any map or layout by name. Layout content (title, legend, north arrow, grid) is not added yet. ArcMap answers that these are ArcGIS Pro only. MCP: `geokit_live` gains the actions `create-map`, `create-layout`, `activate` and the parameters `map`, `layout`, `activate`, `orientation`, `margin_mm`.
- **USLE Soil Loss and Erosion Hazard (`geokit hydro usle`)**: Computes soil loss A = R × K × LS × C × P (t/ha/yr) per land unit with the USLE method of Permenhut P.32/Menhut-II/2009 Bab V, without ArcGIS. Land units come from polygons (`.shp` or `.geojson` in a projected metric CRS, areas from the geometry) or a CSV with an area column in hectares (`--area-field`, default `AREA_HA`), each with K, LS, C and P attributes (`--k-field`, `--ls-field`, `--c-field`, `--p-field`). R comes from an attribute (`--r-field`), one value (`--r`), or a CSV of the 12 long-term mean months (`--r-csv`, columns `MONTH`, `RAIN_CM`, and for Bols `RAIN_DAYS`, `MAXP_CM`) summed with `--r-method bols|lenvain` as printed in P.32/2009 p. 38-39. Each unit gets its erosion class I-V and, with `--solum-field` (soil depth in cm), its erosion hazard class TBE (Tabel 17). A value on a class boundary goes to the higher class (15 → II, 60 → III, 180 → IV, 480 → V; solum 90 and 60 → Sedang, 30 → Dangkal). With `--sdr vanoni|boyce|usda` (no default) the report adds sediment yield per sub-catchment (`--subbasin-field`, otherwise all units as one): SDR on the summed area, sediment yield in t/yr and t/ha/yr, and soil loss in mm/yr with `--bulk-density` (default 1.2 g/cm3). Negative factors and C or P above 1 are refused; K above 0.69 is flagged. Reports go to `.csv`, `.md`, `.json` or a folder with all three, with the area by erosion class and TBE and the sources used; P.32/2009 is marked as revoked. No per-unit geometry is written yet; join the CSV to the polygons by `--id-field`. Safe Mode and `GEOKIT_WORKSPACE_ROOT` (input, rainfall CSV and output) apply. MCP: `geokit_hydro` gains `action: "usle"`; without `out` it is read-only.
- **USLE raster mode (`geokit hydro usle --dem|--ls`, ArcGIS Pro + Spatial Analyst)**: Computes A per cell on the grid of a DEM or a ready LS raster (cell size, extent, snap and CRS, which must be projected in metres). R, K, C, P and soil depth (`--r`, `--k`, `--c`, `--p`, `--solum`) are each a number, a raster (nearest neighbour onto the grid) or polygons with a numeric field (`--k-field` etc., by cell centre); R can also come from `--r-csv`. With `--dem`, LS follows P.32/2009 p. 45-46 from the ArcGIS Pro slope in percent and a slope length L in metres given by the user (`--slope-length`: number, raster or polygons): s ≤ 22% the Wischmeier & Smith form √L(0.0138 + 0.00965 s + 0.00138 s²), s > 22% Gregory with L0 = 22.1 m; 22% itself uses W&S. The report notes that P.32/2009 itself recommends the nomograph over these formulas. The report gives area by erosion class and TBE, total and mean soil loss, and with `--sdr` sediment yield per sub-catchment (`--subbasins` polygons named by `--subbasin-field`, otherwise the whole grid or AOI). `--aoi <polygons>` (e.g. the catchment boundary) limits the computation to cells whose centre lies inside it, so areas, classes, factor checks and sediment yield cover the catchment only; cells with LS = 0 count as A = 0 (class I), as in the owner's Merdada study. `erosion_class.tif` and `tbe_class.tif` carry a `KELAS` text field in their attribute table, so a unique-value legend on it shows the class instead of 1-5: erosion classes as P.32/2009 Tabel 17 states them (`I: < 15 t/ha/th` ... `V: > 480 t/ha/th`; the regulation gives them no names), TBE with the names of p. 53 (`SR-0 Sangat Ringan` ... `SB-IV Sangat Berat`). **Erosion index (Permenhut P.61/2014)**: `--t` gives the tolerated erosion T in t/ha/yr (number, raster or polygons with `--t-field`); GeoKit writes `indeks_erosi.tif` (IE = A / T) and `indeks_erosi_kelas.tif` with the Tabel 5 classes in `KELAS` (`Sangat rendah (IE <= 0.5)` ... `Sangat tinggi (IE > 2.0)`, upper bounds inclusive), and the report gives area per IE class and, per catchment (sub-catchments, AOI or whole grid), IE = total A / total T with its Tabel 5 class and score (weight 10). T comes from the user because Tabel 4 (PP 150/2000) gives a range per soil thickness, not one value; with `--soil-depth` (cm) the report flags the area whose T lies outside that range. T must be > 0. `--raster-out` writes `usle_a_ton_ha_yr.tif`, `erosion_class.tif`, `tbe_class.tif` (with `--solum`) and `ls.tif` (with `--dem`), only after the factors pass the checks: negative cells, C or P above 1, and no overlap are refused; K above 0.69 is flagged; cells without every factor (including the DEM edge, where Slope has no value) are counted in the report. Constant factors, targets (Safe Mode) and `GEOKIT_WORKSPACE_ROOT` are checked before ArcGIS starts. ArcMap 10.x and GDAL are refused. MCP: `geokit_hydro` `usle` takes `dem`/`ls`, `slope_length`, `k`, `c`, `p`, `solum`, `r` (number or path), `subbasins` and `raster_out`; numbers are passed as `--flag=value`, so negative values reach the range checks.
- **Raster Mode for `geokit hydro cn` (ArcGIS Pro)**: An integer land-cover raster (`.tif`/`.img`, projected CRS in metres) as input, with the soil groups in `--hsg-layer` as an integer raster or as polygons that are rasterized onto the land-cover grid (same cells, snap and CRS). Class names come from the raster attribute table (`--lulc-field`), or the pixel value is matched through `--lookup`. ArcGIS Pro combines land cover and soil group and counts the cells of each combination; GeoKit then resolves every combination with the same CN rules, wetland refusals and report as the vector mode, before any raster is written, and ArcGIS Pro writes `cn.tif` (CN at the chosen ARC) and `q_mm.tif` (runoff depth for `--rain-mm`) to `--raster-out`, with cloud cells as NoData. Land-cover cells without a soil group are reported. Safe Mode and `GEOKIT_WORKSPACE_ROOT` (`--hsg-layer`, `--raster-out`) are checked before ArcGIS starts. ArcMap 10.x and GDAL are not supported yet. MCP: `hsg_layer` and `raster_out`; `cn` with `raster_out` is a write.
- **SCS Curve Number Runoff (`geokit hydro cn`)**: Computes direct runoff from a design storm with the SCS-CN method of USDA-NRCS NEH Part 630 Ch. 10 and TR-55, without ArcGIS. Land units come from polygons (`.shp` or `.geojson` in a projected metric CRS, areas from the geometry with holes removed) or from a CSV with an area column in hectares (`--area-field`, default `AREA_HA`). Each unit gets its CN from an attribute (`--cn-field`) or from its land-cover class and hydrologic soil group (`--lulc-field`, `--hsg-field`) through the `klhk-tr55` preset and/or a `--lookup` CSV (`class,a,b,c,d[,source]`, ',' or ';'), which overrides the preset. Dual groups A/D, B/D, C/D need `--dual-hsg drained|undrained` (NEH-630 Ch. 7). The report gives CN and Q per class × HSG, the area-weighted composite CN converted to `--arc 1|2|3` (Table 10-1), Q from the composite and the area-weighted Q of the classes, and the runoff volume; `--ia-ratio` other than 0.2 is allowed with a warning. The `klhk-tr55` preset is a documented draft assumption, since no Indonesian regulation maps the KLHK land-cover classes to CN: sawah uses CN 85 (SNI 2415:2016 Table 8), tambak and rawa 98, cloud is excluded and reported, and mangrove, swamp forest and swamp shrub have no default, so a run that contains them stops and lists their area until their CN is given with `--lookup`. For wetland, paddy and pond classes the report shows their share of the area and how the composite CN and Q change with the CN of the draft TR-55 mapping and of Krisnayanti et al. (2021). Reports go to `.csv`, `.md`, `.json` or a folder with all three and cite the method source and every CN source used. Safe Mode and `GEOKIT_WORKSPACE_ROOT` (input, lookup and output) apply. MCP: `geokit_hydro` gains `action: "cn"`; without `out` it is read-only.
- **Monthly Water Balance (`geokit hydro water-balance`)**: Computes a catchment's monthly water balance from a CSV of rainfall and potential evapotranspiration, without ArcGIS. `--method mock` follows F.J. Mock (1973), the method of KP-01 PUPR: limited evapotranspiration, soil moisture, groundwater storage, base flow and direct runoff, and river discharge in m3/s for a catchment of `--area-km2`, with dependable flows Q80/Q90 (Weibull P = m/(N+1)). `--method thornthwaite` follows Thornthwaite–Mather (1957): APWL soil-moisture bookkeeping with actual evapotranspiration, deficit and surplus (no discharge). Formulas and test values come from the GeoKit parameter catalog. When a dry spell empties the soil, Mock's evapotranspiration is not reduced, so the report states how many mm of it had no water to come from (`ea_unmet_mm`) and in which months. The CSV may use `,` or `;` (with decimal commas, as Excel saves it in Indonesian), a UTF-8 BOM, a `MONTH` or `DATE` column (days per month from the label, leap years included, or `DAYS_IN_MONTH`) and custom column names (`--col-*`). Reports go to `.csv`, `.md`, `.json` or a folder with all three, and name the method source, the parameters, and which ones were left at GeoKit's starting values for calibration. Safe Mode and `GEOKIT_WORKSPACE_ROOT` apply. MCP: `geokit_hydro` gains `action: "water-balance"` (`dem` is now only required for the DEM actions); without `out` it is read-only.
- **Shoreline Change Analysis (`geokit coastal shoreline`)**: DSAS-style statistics from a baseline and two or more dated shorelines, natively in Rust. Transects are cast every `--spacing-m` along the baseline, starting at its first vertex, to the right (default), left or both sides, `--length-m` long. Where a shoreline crosses a transect more than once, the crossing closest to the baseline is kept (`--intersect-rule farthest` for the other). Per transect: SCE, NSM, EPR with its uncertainty and ECI, LRR with LSE, LCI and R², and WLR (weights 1/u²) with WSE, WCI and WR² (USGS Open-File Report 2018-1179). Confidence 95 % by default (`--confidence`). Class: `Abrasi` / `Akresi` when LRR is beyond ±LCI (EPR vs EPRunc for two shorelines), else `Stabil`. Shorelines come from `--shorelines "file:YYYY-MM-DD[:unc_m]",...` or `--shorelines-dir` with a date attribute (`--date-field`, optional `--unc-field`); missing uncertainties use `--default-unc-m` (10 m) and are listed in the report. Distances are positive seaward, so the baseline must lie onshore. Inputs must share one projected metric CRS (UTM or TM-3 shapefiles with `.prj`, or GeoJSON with an EPSG `crs` member); geographic and Web Mercator data are refused with the reprojection command to use. Outputs: `transects_stats.shp` (+ `.prj`) and `.geojson`, `intersections.geojson`, `shoreline_summary.csv` and `.md`; `--json` prints the summary. Safe Mode, `--overwrite` and `GEOKIT_WORKSPACE_ROOT` apply. MCP: new tool `geokit_coastal` (`action: "shoreline"`).

### Fixed
- **`geokit fetch landsat|sentinel --clip-aoi`: a Band That Missed `/vsicurl/` Landed on Another Grid and Left Temp Files**: When the windowed `/vsicurl/` read failed for one band (a network hiccup), that band was downloaded whole and clipped with `gp project` + `gp clip`, which put it on a grid shifted from the other bands (LE07 2001 at Sayung: 515x442 vs 516x443, origin off by 25 m / 5 m) and left `*.epsg<code>.tmp.*` files (`.tfw`, `.tif.aux.xml`, `.tif.ovr`, `.tif.xml`) next to it. The downloaded band now goes through the same `gdalwarp -cutline -crop_to_cutline` call, so it is pixel-identical to a `/vsicurl/` result (checked on that scene); `gp project` + `gp clip` is used only without GDAL, for every band alike. Temporary rasters are removed with their sidecars, also when a step fails. The manifest names the path per band in `clip_method` (`gdalwarp-vsicurl`, `gdalwarp-local`, `geokit-project-clip`).
- **ArcGIS Pro Atlas, Layout Text and Export No Longer Use an Unrelated Layout**: When a map view was active, `geokit live atlas` took the project's first layout and its first map frame even if that frame showed another map, so it exported pages of an unrelated layout; `geokit live layout` changed the text of that layout, and `geokit live export` could export it when the active view was neither a map nor a layout. They now use `--layout`, the active layout, or the only layout with a map frame showing the target map, and otherwise stop with a message that names the layouts and suggests `create-layout`. With a layout view active, commands used the project's first map; they now use the map of the layout's only map frame, or ask for `--map`.
- **`--quiet` Also Silences Runner Output Through the ArcPy Daemon**: With a running `geokit daemon`, the runner's progress lines were printed even under `--quiet`, while the direct ArcGIS subprocess sent them to null. Both paths now behave the same, so `--json` output stays pure JSON.
- **Category and Graduated Styles Draw Lines Again in ArcGIS Pro**: `geokit live style --mode unique` (and `graduated`) on a polyline layer in ArcGIS Pro drew nothing, because the bridge set every class symbol's outline width to 0, which on a line symbol is the line width itself. Lines now get `--width` (default 1.4 pt), points get `--size`, and polygons keep `--outline-width`. The class order given in `--classes` now decides which `--colors` each class gets, as it already did for rasters and in ArcMap; before, classes were sorted by name, so colors could land on the wrong class. Layer manifests (`live add-manifest`) with these styles are fixed too. **Reinstall the Pro bridge** (`geokit live install-pro-bridge`) and restart it in ArcGIS Pro to get the fix.
- **`Start GeoKit Live Bridge` Loads a Reinstalled Bridge**: After `geokit live install-pro-bridge`, running Stop and then Start from the GeoKit toolbox in the same ArcGIS Pro session kept running the old bridge code. Start now stops the running bridge, reloads the bridge file from disk, and starts it again, so a reinstall takes effect without restarting Pro. Running Start while the bridge is already running restarts it. After installing this version once, refresh the toolbox in the Catalog pane (or restart Pro) so Pro picks up the new toolbox.

## [2.19.1] - 2026-12-04

### Fixed
- **GeoJSON Inputs No Longer Lose Their Features on ArcGIS Pro (P0-4)**: With `--engine arcgis`, a GeoJSON input of points or lines (`gp clip pts.geojson --aoi aoi.geojson`) came out as an empty polygon layer while the command still reported OK, because `JSONToFeatures` assumes polygons unless told otherwise. The geometry type is now read from the file (Point, MultiPoint, LineString/MultiLineString, Polygon/MultiPolygon; FeatureCollection or a single Feature, also with a UTF-8 BOM) and passed on. The staged copy must hold every feature of the file. A file that mixes geometry types, holds an unsupported type, or loses features while staging is refused with a message naming the file, and no temporary files are left behind. `--engine auto` and `gdal` were not affected.
- **ArcMap Refuses GeoJSON Inputs Clearly**: ArcMap 10.x cannot read GeoJSON, so `--engine arcmap` with a `.geojson` input failed with an unhelpful ArcPy error. It now stops before running the tool and suggests `--engine arcgis`, `--engine gdal`, or converting the file to `.shp` first.

## [2.19.0] - 2026-12-03

### Security
- **Bridge & Daemon Auth Fails Closed (S3, S11)**: The ArcMap add-in, ArcGIS Pro bridge and both ArcPy daemons now reject every request without a valid token. Previously they accepted all requests when no `~/.geokit/token` existed yet. Each server creates the token itself at start-up when it is missing. The token comes from the OS CSPRNG, the file is created atomically (an existing token is never replaced), and access is restricted to the current user (Windows ACL / mode `0600`). The CLI now generates tokens from the OS CSPRNG too, replacing the SipHash-based generator. No new setup steps: the CLI and the servers read the same file. **Reinstall the ArcMap add-in / Pro bridge and restart ArcMap/Pro** to get the fix.
- **Dangerous `gp run` / `live run-gp` Tools Blocked over MCP (S5)**: Agents can no longer call ArcPy tools that delete or rewrite data or run arbitrary Python/SQL (`Delete*`, `Remove*`, `Truncate*`, `ImportToolbox`, `CalculateField`, `CalculateValue`, `Execute*SQL`) through `geokit_gp` (`action: "run"`) or `geokit_live` (`action: "run-gp"`). The refusal names the safe alternative (`calc-field`) and the operator opt-in `GEOKIT_MCP_ALLOW_RUN_GP=1`; `GEOKIT_MCP_READONLY` and `GEOKIT_WORKSPACE_ROOT` still apply when opted in. Only plain tool names (`Buffer_analysis`) are accepted from agents, and the gate is also enforced inside `gp run` / `live run-gp` whenever they run under MCP, so a `pipeline run` step cannot bypass it. Every `run` / `run-gp` call is logged in `mcp_audit.jsonl` with the requested `gp_tool`. The CLI is unchanged.
- **`GEOKIT_WORKSPACE_ROOT` Enforced on the Remaining Native Writers (M3 residual)**: `toolbox create`, `model ahp --out`, `gp export-table`, `gp summary --out`, `raster georef --report`, `agri eudr-check --out <dir>` and `init` now refuse an output outside the workspace root before creating any file or folder. `move_path` / `move_bundle_atomic` also check both ends, refusing a whole bundle up front rather than half-moving it.
- **`live add`, `add-manifest` and `run-gp` Confined to the Workspace Root**: With `GEOKIT_WORKSPACE_ROOT` set, `live add` checks its path and every layer it finds in a folder, `live add-manifest` checks the manifest and every item path (absolute, or relative such as `../luar.shp`), and `live run-gp` checks its path-like tool arguments, also when run directly from the CLI. Before, only the MCP gate checked them, and only some keys: over MCP, a path passed as `layer` or `pattern`, or listed inside a manifest, loaded data from outside the root.
- **`organize` Refuses Unsafe `[folders]` Targets (L6 follow-up)**: A `[folders]` target in `geokit.toml` may no longer contain `.` segments, Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`9`, `LPT1`–`9`, also in any case, with an extension such as `NUL.txt`, or with trailing spaces or periods) or segments ending in a space or period. Windows treats such names as devices or silently renames them, and a `.` target let files skip their category folder.

### Added
- **Layer-Tree Manifests (`geokit live add-manifest`)**: Load a whole map structure from one `.json` or `.toml` file: groups (nested), layer order as listed (top to bottom, as in the Contents pane), display names, visibility and `live style` options per layer. Relative paths start from the manifest's folder (or `base_dir`). One failing layer does not stop the rest; all errors are listed at the end. Unknown keys and style options are rejected, so typos do not pass silently. The bridges' `add_layer` now accepts `position` (top/bottom inside a group), `name` and `visible`, and `group_layers` accepts `visible`; the Pro bridge also finds layers by full TOC name (`Group\Layer`). MCP: `geokit_live` `action: "add-manifest"` with `path`.
- **Group Layers in `geokit live`**: `live add <path> --group "02 Turunan/Indeks Satelit"` puts new layers in a group, and `live group <group> [--layer NAME]...` creates a group or moves existing layers into it (exact TOC names). Nest groups with `/`. In ArcGIS Pro 3.x missing groups are created; ArcMap cannot create group layers from Python, so the group must exist there (the error says how to make it). MCP: `geokit_live` gains `action: "group"`, `group` and `layers`. Reinstall the ArcMap add-in / Pro bridge to use it.
- **Add-In / Pro Bridge Version Warning**: The ArcMap add-in and ArcGIS Pro bridge report their geokit version (`bridge_version`) on `ping`. `geokit live ping` and `geokit doctor` warn when it differs from the binary, or when an add-in older than 2.19 does not report it, and tell you to reinstall (`geokit live install-addin` / `install-pro-bridge`) and restart ArcMap/Pro. `live ping` JSON and `doctor --json` gain `bridge_version` and `bridge_version_mismatch`. `doctor` pings with a 3 s timeout.

### Fixed
- **ArcGIS Pro Live Bridge Works Again**: Every `geokit live` command sent to ArcGIS Pro failed with `OSError: CURRENT`, because `arcpy.mp.ArcGISProject("CURRENT")` only works on Pro's main thread, while requests run on socket worker threads. The bridge now takes the project handle once in `start_bridge()` on the main thread and reuses it for each request. Reinstall with `geokit live install-pro-bridge` and start the bridge again in Pro. CLI errors no longer always say "ArcMap" when the Pro bridge answered.
- **`fetch sentinel` / `landsat --clip-aoi` Clip in the Cloud Again**: The GDAL `/vsicurl/` windowed clip always failed because `gdalwarp` could not guess an output format from the `.part` file name, so every band was downloaded whole (about 88 MB per Landsat band, timing out on slow links). It now passes `-of GTiff`: Kota Semarang's four Landsat bands take about 23 s instead of failing after 10 minutes.
- **`fetch osm` Survives Busy Overpass Servers**: A server answering 200 with an HTML/XML error page is no longer taken as a reply; the next server is tried. Queries allow 120 s on the server and 180 s on the client (city-sized replies take about a minute), and when every server is busy the request is retried after 15 s and 30 s.
- **`live style` on Raster Layers in ArcGIS Pro**: Styling a raster did nothing while still answering `ok` (only feature layers were handled). `mode: unique` now colours class rasters (`colors` in the order of `classes`, else by value); other raster modes return a clear error instead of a silent no-op.
- **`live export` from an ArcGIS Pro Map View**: Exporting failed with `MapView.exportToPNG() missing 2 required positional arguments`. The Pro bridge now passes a pixel size (1920×1080 at 96 dpi, scaled with `--dpi`).
- **`gp run` Path Heuristic Narrowed (N2)**: The runners' `_maybe_absolutize_gp_arg()` now resolves real paths first: a known GIS extension, a `.gdb` dataset, or an existing file/folder, including names with spaces, `(` or `+` (`roads (1).shp`, `a+b.shp`). A not-yet-existing output without an extension is resolved only with an explicit `./` / `../` prefix, with backslashes (`outputs\roads_buf`), or when it points into an existing folder (`hasil/klip_desa`). Keywords and values with `/` (`POP/AREA`, `ALL/NONE`, `12/25/2020 10:30:00`) are passed through unchanged. The Rust confinement check still covers everything the runners resolve.
- **TOC Layer Names No Longer Treated as Paths (N5, R2)**: With `GEOKIT_WORKSPACE_ROOT` set, a `layer` that names a layer in the map is no longer checked against the root: in `geokit_live` (every action except `add` and `add-manifest`) and in `map style`. That fixes layers inside a group (`Grup\Layer`, `02 Turunan/Indeks`), which were refused as "outside GEOKIT_WORKSPACE_ROOT" when the MCP server was started outside the root, and a name such as `Jalan`, which was refused when a file of that name existed in the current folder. Where `layer` is a dataset path it stays confined, now also without a separator (`jalan.shp` resolves against the current folder): `map add-layer`, and `live add` / `add-manifest`, whose file argument MCP fills from `layer`.
- **`live layer-info` on Feature Layers in ArcGIS Pro**: Every feature layer failed with `"<name>" does not exist`, because `arcpy.ListFields()` on a layer object fails on the bridge's worker threads. Fields are now read from the layer's data source, also for `live atlas`. Reinstall with `geokit live install-pro-bridge` and reload the bridge in Pro.
- **`gp run` Accepts `POP/AREA`-Style Values With a Workspace Root (R1)**: The N2 narrowing had only been made in the Python runners. With `GEOKIT_WORKSPACE_ROOT` set, the Rust confinement check still took every value with `/` for a path, so `POP/AREA`, `ALL/NONE` or `12/25/2020 10:30:00` were refused as "outside GEOKIT_WORKSPACE_ROOT". The check now follows the runners: values with spaces, `(`, `)`, `+`, `[` or `]` pass, and a `/`-only value is confined only when its parent folder exists in the current folder (`hasil/klip_desa`). Backslash and drive-relative paths (`outputs\roads_buf`, `D:hasil\out`), `..`, GIS extensions and existing files are still confined.
- **`fetch osm` Rejects Overpass Error Remarks (R5)**: A query that times out or runs out of memory on the server still answers 200 with valid JSON, an empty or cut-off `elements` list and a `remark` such as `runtime error: Query timed out ...`. That reply was saved as a valid (but empty or partial) layer. It is now refused like an error page: the next server is tried, then the backoff rounds.
- **ArcMap Runner Matches Non-UTF-8 Paths Correctly (L4 follow-up)**: `_norm_path()` in `arcmap_runner.py` now decodes byte paths that are not UTF-8 with the system filesystem encoding before falling back to Latin-1. Self-overwrite checks therefore recognise ANSI paths, for example with an en dash (`\x96` in CP1252), against the same path given as Unicode. A decode that loses characters (`U+FFFD`, which Python 2.7 `mbcs` produces under the Windows UTF-8 code page) falls back to Latin-1, so two different byte paths are never treated as the same file.

### Changed / Behaviour Notes
- With `GEOKIT_WORKSPACE_ROOT` set, inputs are confined as well as outputs (N4): reading from a shared data folder outside the root is refused. Since the M3 residual fix above, this now holds for every native writer, so the "not yet confined on the plain CLI" list in the 2.18.1 notes no longer applies.

## [2.18.1] - 2026-12-02

### Security (Verification Follow-up M1, M3, L6)
- **`gp run` / `live run-gp` Workspace Confinement Bypass Closed (M1)**: Replaced loose `=` / `in_memory` skips with `gis::is_path_like_arg()` so paths containing `=`, spoofed `in_memoryX\..\..`, and bare relative dataset names (`evil.shp`) are strictly confined under `GEOKIT_WORKSPACE_ROOT` while preserving expressions (`!POP! / !AREA!`), SQL (`NAME = 'A/B'`), and dates (`1/1/2020`).
- **`gp run` Path Detection Matches the Runners (N3)**: `gis::is_path_like_arg()` also treats extension-less relative args with a separator (e.g. `outputs\roads_buf`) as paths — mirroring the runners' `_maybe_absolutize_gp_arg()` rule — so they are confined too.
- **`GEOKIT_WORKSPACE_ROOT` Enforcement in GDAL, fetch, raster, pipeline & ArcGIS payloads (M3)**: Enforced `GEOKIT_WORKSPACE_ROOT` directly across all 19 path-taking GDAL engine entry points (`engine/gdal.rs`), `fetch` / `fetch_stac` (before directory creation or network requests), `raster align` / `extract-points` (before file existence checks), `pipeline` entry points, and expanded ArcGIS/ArcMap `enrich_payload` keys (`reference`, `band_a`, `band_b`, `layer`, `args`, `weighted_inputs`, CSV `inputs`/`rasters`).
- **`geokit organize` `[folders]` Path Traversal Blocked (L6)**: Validated all `[folders]` targets from `geokit.toml` to reject absolute paths or `..` traversal outside the target directory.

### Fixed (Verification Follow-up M2, L1, L2, L4, L5)
- **Batch Safe Mode Per-Item Resilience (M2)**: Moved `resolve_out_target` inside per-item `try` blocks across 16 batch loops in `arcpy_runner.py` and `arcmap_runner.py` so a single Safe Mode conflict records a per-item failure and continues processing remaining items instead of aborting the whole batch.
- **GDAL `PROJ_LIB` Detection Accuracy (L1, N1)**: `derive_data_dirs_for_bin()` now requires `proj.db` inside candidate `proj` dirs. When no binary-adjacent `proj` dir can be derived, `apply_gdal_env()` removes both inherited `PROJ_LIB` and `PROJ_DATA` so GDAL uses its compiled-in search path — an inherited dir is never trusted just because it contains a `proj.db` (a PostGIS `proj.db` with an incompatible layout version caused P0-3).
- **`gp run` Relative Path Heuristic (L2)**: `_maybe_absolutize_gp_arg()` no longer absolutizes bare field names/keywords (like `data`, `.`) that happen to match a file in `cwd`, while resolving relative extensionless paths with separators (e.g. `outputs\roads_buf`) against caller `cwd`.
- **ArcMap Python 2.7 Unicode Path Normalization (L4)**: `_norm_path()` in `arcmap_runner.py` now handles `unicode` paths safely without `UnicodeEncodeError`.
- **ArcMap `AddInFoldersList.xml` Case-Insensitive Dedup (L5)**: `install-addin` deduplicates folder paths case-insensitively on Windows so mixed/upper-case duplicates are never added.

### Changed / Behaviour Notes (L3 — v2.18.0 & v2.18.1)
- `geokit webmap` and `geokit report` now follow Safe Mode by default and refuse to overwrite an existing output file unless `--overwrite` is passed.
- `geokit gp convert <in> --to geojson` with `--engine auto` now routes to GDAL automatically when GDAL is available.
- With `GEOKIT_WORKSPACE_ROOT` set, **inputs are confined as well as outputs** (GDAL engine, `fetch --aoi`, `raster align` inputs, `pipeline run <file>`), matching the MCP layer: reading from a shared data folder outside the root is refused. Not yet confined on the plain CLI: `toolbox`, `model ahp --out`, `gp export-table` / `gp summary` native writers, `raster georef --report`, `agri` directory outputs, bundle copy, and `init`.
- Batch geoprocessing (`project`, `clip`, `buffer`, `dissolve`, `intersect`, `erase`, `spatial-join`, `flatten-2d`) now enforces Safe Mode per item in output directories (refusing existing targets without `--overwrite`, counting them as item failures, and continuing the rest of the batch).

## [2.18.0] - 2026-12-02

### Fixed (Audit P0 Functional Bugs)
- **ArcMap Add-In COM `_release` Export & Cleanup (P0-1)**: Re-exported `_release` (plus `release` alias) from `addin/arcmap/Install/arcobjects.py`, added non-raising `_safe_release(*ptrs)` in `geokit_addin.py` `finally` blocks, bumped `addin/arcmap/config.xml` `<Version>` to `2.18.0`, and rebuilt `geokit-arcmap.esriaddin`.
- **ArcPy / ArcMap Runner NameError & Format Fixes (P0-2 + P3 `math`)**: Fixed undefined helper names (`build_output_path` -> `resolve_out_target`, `ensure_spatial_analyst` -> `checkout_spatial_analyst`, `check_safe_output` -> `_check_safe_output(..., overwrite)`), added module-level `import math` in both runners, fixed `_safe_geodesic_ha` default arg in `flood-inundation` and `exposure`, and escaped `100%%` in ArcMap HTML reports. Added `pyflakes` checks over `scripts/` and `addin/` to `tests/python_runner_checks.py` and CI.
- **GDAL / PROJ Environment Isolation (P0-3)**: Added `derive_data_dirs_for_bin()` and `apply_gdal_env()` so GDAL child processes (`gdal`, `db`, `agri`, `fetch stac`) pair `PROJ_LIB`/`PROJ_DATA`/`GDAL_DATA` with the resolved GDAL binary (or clear foreign machine `PROJ_LIB`, e.g. PostGIS vs Conda/QGIS) and prefer sibling binaries. `geokit doctor` now prints resolved `PROJ data`.
- **GeoJSON Auto-Engine Routing & ArcPy Staging (P0-4)**: `--engine auto` now routes `.geojson` inputs/AOIs/outputs (and `gp convert --to geojson`) to GDAL when available; ArcPy/ArcMap runners automatically stage `.geojson` inputs to temporary shapefiles via `JSONToFeatures` and clean up in `finally`.
- **ArcGIS Pro Live Bridge Protocol Parity (P0-5)**: Aligned all 22 `live.rs` actions and keys in `scripts/arcgis_pro_live_bridge.py` (`set_definition_query`, `set_visibility` `visible`, `apply_symbology` `lyr_file`, `zoom_to_layer` `"__full__"`, `layout_update`, and `stop_bridge()`).
- **`gp run` Argument Resolution (P0-6)**: Fixed `_maybe_absolutize_gp_arg` in both runners so expressions (`!POP! / !AREA!`), SQL clauses (`NAME = 'A/B'`), and dates (`1/1/2020`) are never mangled into filesystem paths, while real relative paths resolve cleanly against the caller's `cwd`.
- **Windows cp1252 Piped Stdout Encoding (P0-7)**: Removed all non-ASCII literals from runner/bridge `print()` calls, moved `cmd_intersect` status output outside its `try:` block, and set `PYTHONIOENCODING=utf-8` (+ `PYTHONUTF8=1` for Pro) on all Python child spawns.

### Security (Audit P1 High)
- **Untrusted Project `geokit.toml` Interpreter Override Blocked (S1)**: Stripped `arcgis.propy` and `arcmap_python` from project-local `geokit.toml` with a stderr warning (unless `GEOKIT_TRUST_PROJECT_CONFIG=1`), loading trusted interpreter overrides from user-level `~/.geokit/config.toml`, env, or CLI flags instead.
- **`GEOKIT_WORKSPACE_ROOT` Confinement Hardening (S2)**: Rewrote `clean_norm_path` with lexical `.`/`..` normalization, deepest-existing-ancestor canonicalization, UNC-safe `\\?\` stripping, and component-wise prefix matching on Windows; extended MCP validation to `pour_point`, `layer`, comma-separated `rasters`/`inputs`, and path-like `args`; enforced workspace root in the engine layer (`enrich_payload`) and native writers.
- **`GEOKIT_MCP_READONLY` `dry_run` Bypass Closed (S4)**: `is_readonly_mcp_call` now honors `dry_run: true` strictly for tools that actually forward `--dry-run` (`organize`, `sanitize`, `clean`, `pipeline run`, `db push/pull`).

### Fixed (Audit P1 Data Safety)
- **Safe Mode Gaps in Python Runners (P1-DS1, DS2, DS3, DS5, DS6)**:
  - `resolve_out_target` now refuses `dst == src` even with `--overwrite`, enforces Safe Mode on directory outputs, and disambiguates colliding batch stems (`_2`, `_3`, …) across `resolve_out_target`, `cmd_split`, `cmd_convert`, and `cmd_layout_export`.
  - Unified `_collect_payload_inputs()` covers `overlay`, `table` (non-output actions), `extent`, `near_layer`, `points`, `raster`, `band_a`/`band_b`/`multiband`, and `pour_point` in both direct and daemon execution paths.
  - Deferred `Delete` on pre-existing outputs until AFTER raster/contour computation succeeds in both Pro and ArcMap runners.
  - Bounded `ast.Pow` and `pow()` exponents against CPU/memory DoS (`9**9**9**9`), and added two-pass read-only pre-evaluation to `cmd_calc_field` so mid-cursor `NULL`/division-by-zero errors leave the dataset completely untouched.
- **Native Rust Safe Mode & `clean` Exit Code (P1-DS4, DS7)**:
  - Added centralized `gis::check_safe_output_path()` enforcing Safe Mode, input self-overwrite protection, and `.shp` sidecar (`.shx`/`.dbf`/`.prj`) checks across `webmap`, `report`, `accuracy`, `survey`, and `agri`.
  - `geokit clean` now exits non-zero when any clutter file fails to delete.

## [2.17.1] - 2026-12-02

### Fixed
- **MCP Duplicate `--overwrite` Crash (6 Tools)**: Removed redundant per-tool `--overwrite` pushes in `geokit_hydro`, `geokit_live`, `geokit_pipeline`, `geokit_fetch`, `geokit_model`, and `geokit_db` (which collided with the global `--overwrite` flag and caused `clap` to reject `overwrite: true`), and removed local `--overwrite` shadowing on `geokit live atlas`.
- **MCP `GEOKIT_WORKSPACE_ROOT` Confinement Accuracy**: Added missing path keys (`polygon_out`, `inset_layer`, `inset_petunjuk`, `lyr`, `lyrx`) to workspace confinement validation, and exempted `geokit_db`'s SQL `table` name argument from filesystem path checks.
- **Universal Windows UTF-8 BOM Resilience**: Added centralized `read_text_no_bom()` across `geokit.toml`, `pipeline.toml`, pipeline checkpoints, `accuracy`, `model ahp`, `gp summary`, `gp export-table`, `shp.rs`, and `agri` so files saved with UTF-8 BOM (PowerShell 5.1, Notepad, Excel CSV UTF-8) never fail to parse.
- **EUDR Raw GeoJSON Coordinate Precision**: `geokit agri eudr-check` now inspects raw GeoJSON coordinate tokens before `f64` parsing strips trailing zeros (`111.600000` -> 6 decimals with 0 false `LOW_PRECISION` warnings, while truncated `111.601` still warns accurately).

### Added
- **`TROUBLESHOOTING.md`** & documentation sync across `README.md` and `README.id.md` (25 MCP tools).

## [2.17.0] - 2026-12-02

### Added
- **Good Agricultural Practices (GAP) & Plantation Agronomy (`geokit agri`, 100% Native Rust) + 25th MCP Tool (`geokit_agri`)**:
  - `geokit agri eudr-check`: Audits plantation `.shp`/`.geojson` plots against **Regulation (EU) 2023/1115 Art. 2(28) & EU TRACES NT** (WGS84 `EPSG:4326`, `[lon, lat]` swap detection, `> 4 ha` mandatory Polygon rule, `>= 6` decimal precision check, ring closure, segment self-intersection, pairwise plot overlaps, `<= 25 MB` payload limit) + optional `--exclude` conservation overlays with **PP No. 38/2011 & Permen PUPR No. 28/PRT/M/2015** riparian/spring buffer presets (`sungai-besar` 100m, `sungai-kecil` 50m, `danau` 50m, `mata-air` 200m) and **PP No. 57/2016** protected peat depth filter (`>= 3.0 m`). Exports clean `eudr_ready.geojson` (RFC 7946 winding, 6 decimals, TRACES properties) and Markdown/CSV/JSON audit reports with legal citations.
  - `geokit agri population`: Computes gross area, exact non-double-counted exclusion deduction (horizontal slab union-intersection engine), unproductive infrastructure deduction (`--unproductive-pct`), effective planting area, and tree/seedling population (`--reserve-pct`) using verified **Ditjenbun / PPKS / Puslitkoka / Puslit Karet** presets (`sawit`, `sawit-mineral`, `sawit-gambut`, `kopi-arabika`, `kopi-arabika-tinggi`, `kopi-robusta`, `kopi-robusta-miring`, `kakao`, `karet`, `karet-lebar`) or `--commodity custom` overrides.
  - `geokit agri slope-guide`: Classifies agricultural slope datasets (`.shp`, `.geojson`, `.csv`, `.asc`, or `.tif` via GDAL) into **Permentan No. 47/Permentan/OT.140/10/2006** conservation classes (`<8%`, `8-15%`, `15-25%`, `25-40%`, `>40%`) with seasonal-vs-perennial crop area quotas and terracing recommendations, or custom user `--breaks`.

## [2.16.0] - 2026-12-02

### Added
- **Coastal / Rob Flood Inundation (`geokit hydro flood-inundation`)**: Multi-scenario Bathtub Model (`--levels 0.5,1.0,1.5`, optional `--aoi`) generating lossless LZW depth GeoTIFFs (`depth_<L>m.tif`), dissolved flood polygons with `LEVEL_M` & geodesic `AREA_HA`, and Markdown/CSV/JSON summary tables on both ArcGIS Pro and ArcMap 10.x.
- **Hazard Exposure & Economic Loss Estimation (`geokit gp exposure`)**: Intersects hazard zones with polygon, polyline, or point assets (buildings, cropland, roads) with native preflight validation, geodesic exposure quantities (`ha`/`km`/`count`), configurable `--damage-ratios`, `--value-field` / `--unit-value` economic loss calculation, and Markdown/CSV/HTML/JSON reports.
- **MCP Integration**: Added `flood-inundation` to `geokit_hydro` and `exposure` to `geokit_gp` (including workspace path enforcement on `assets`).

## [2.15.0] - 2026-12-02

### Added
- **Batch PostGIS Sync (`geokit db push|pull|tables`) + 24th MCP Tool (`geokit_db`)**:
  - `geokit db push <file|folder> --dsn ... [--schema public] [--srid 32749] [--mode fail|append|overwrite]`: Batch-uploads `.shp`/`.gpkg`/`.geojson`/`.kml`/`.gpx` into PostgreSQL/PostGIS via GDAL `ogr2ogr` with `PG_USE_COPY`, `UTF-8`, automatic `GIST` spatial index, `PROMOTE_TO_MULTI`, SQL identifier validation, and Safe Mode default (`fail`).
  - `geokit db pull --tables t1,t2|--all --out <dir|file.gpkg> [--to gpkg|shp|geojson] [--where ...]`: Exports PostGIS spatial tables to multi-layer GeoPackage, Shapefile, or GeoJSON.
  - `geokit db tables`: Lists spatial tables in a schema (read-only).
  - Supports `GEOKIT_PG_DSN` env var and **redacts passwords** across all stdout, stderr, `--dry-run`, and JSON reports.

## [2.14.1] - 2026-12-01

### Fixed
- **`geokit update` GitHub API 403 Rate-Limit Resilience**: Added optional `GITHUB_TOKEN`/`GH_TOKEN` support plus an automatic zero-rate-limit fallback via `github.com/.../releases/latest` HTTP redirect resolution so `geokit update` works reliably even on shared IPs where unauthenticated `api.github.com` hits HTTP 403.
- **Documentation Sync**: Updated `README.md`, `README.id.md`, and `CHANGELOG.md` to reflect all `v2.6.1`–`v2.14.1` features and **23 MCP tools**.

## [2.14.0] - 2026-12-01

### Added
- **ModelBuilder+ (`geokit pipeline to-pyt` & `geokit pipeline graph`)**:
  - `geokit pipeline to-pyt <pipeline.toml> --out <Workflow.pyt>` compiles any declarative `pipeline.toml` into an ArcGIS Pro & ArcMap 10.x ModelBuilder-ready Python Toolbox (`.pyt`) with live progress streaming and checkpoint resume.
  - `geokit pipeline graph <pipeline.toml> [--out flow.md|.mmd|.svg|.html]` infers step-to-step data dependencies automatically and exports publication-ready Mermaid diagrams, vector SVGs, or interactive HTML flowcharts with 1-click SVG download.
  - Wired `to-pyt` and `graph` into MCP `geokit_pipeline`.

## [2.13.1] - 2026-12-01

### Fixed
- **External Audit Hardening**:
  - **Pipeline `--resume` Integrity**: Checkpoint `.state.json` now persists SHA-256 `pipeline_sha256` and per-step `step_hashes`; `--resume` refuses to skip any previously completed step whose definition or order changed.
  - **STAC Band Completeness**: `fetch sentinel` / `landsat` now track `missing_bands` per scene, prefer complete scenes, and fail clearly unless `--allow-partial` is explicitly passed (marking `partial: true`, `ok: false`).
  - **Strict Calendar & RFC 3339 Dates**: Replaced format-only date checks with strict Gregorian calendar (including leap years) and RFC 3339 UTC timestamp validation.
  - **Exact Survey Block Coverage**: Replaced 25-point grid sampling in `survey blocks` with exact Sutherland-Hodgman polygon-rectangle intersection area (subtracting interior holes).
  - **DBF Writer & WorldCover Reuse**: Added 10-character DBF column deduplication + 254-byte string width support in `shp.rs`, and GeoTIFF magic header validation before reusing cached WorldCover tiles.

## [2.13.0] - 2026-12-01

### Added
- **Analytical Hierarchy Process (`geokit model ahp`) + 23rd MCP Tool (`geokit_model`)**: 100% Native Rust Saaty AHP pairwise weighting (`eigenvector` & `geometric`), $\lambda_{\max}$, CI, RI ($n=1\text{–}15$), CR `< 0.10` validation (`--strict`), top inconsistency diagnostics, Markdown/JSON/CSV reports, and ready-to-run `raster weighted-sum` & `gp calc-field` snippets.
- **Self-Update (`geokit update`)**: Checks GitHub Releases, verifies `SHA256SUMS.txt` using pure-Rust FIPS 180-4 SHA-256, stops active daemons, and atomically replaces the binary across Windows/Linux/macOS.

## [2.12.0] - 2026-12-01

### Added
- **Zero-API-Key Satellite & Land Cover Downloads (`geokit fetch sentinel|landsat|worldcover`)**:
  - `fetch sentinel`: Element84 Earth Search STAC API (`sentinel-2-l2a` COGs), cloud filtering (`--max-cloud`), band aliases (`B02..B12`, `scl`, `visual`), `--search-only`, and fast `/vsicurl/` COG `--clip-aoi`.
  - `fetch landsat`: Microsoft Planetary Computer STAC API (`landsat-c2-l2` including thermal `lwir11`/`lst`) with automatic free anonymous SAS signing.
  - `fetch worldcover`: ESA WorldCover 10m (`2021 v200` / `2020 v100`) public AWS Open Data 3°×3° tiles + 11-class legend manifest.

## [2.11.0] - 2026-12-01

### Added
- **Batch Map Series / Atlas Export (`geokit live atlas`)**: Loops over unique feature values (e.g. Kecamatan/Desa) inside live ArcMap 10.x or ArcGIS Pro, auto-zooms with padding & optional `--scale auto`, updates PerKaBIG layout elements (`lbl_nama_wilayah`, `lbl_judul`, `skala_angka`), shifts `Petunjuk Letak Peta`, respects Safe Mode (`--overwrite`), restores original map state in `finally:`, and exports 300 DPI PDF/PNG/JPG series.

## [2.10.0] - 2026-11-27

### Added
- **Drone & Photogrammetry Survey Planning (`geokit survey blocks|gcp`) + 22nd MCP Tool (`geokit_survey`)**: Pure-Rust uniform flight block grid generator (serpentine ordering, `.shp`/`.kml`/`.geojson`/`.csv` + `--split-kml` for DJI Pilot 2) and farthest-point GCP/ICP ground control placement.

## [2.9.0] - 2026-11-27

### Added
- **Scientific Accuracy Assessment (`geokit accuracy sample|matrix|rmse|roc`) + 21st MCP Tool (`geokit_accuracy`)**: Pure-Rust Stratified Random sampling (`.shp`/`.kml`/`.geojson`/`.csv`), Confusion Matrix (OA, Kappa, PA/UA, F1), RMSE/MAE/Bias/$R^2$/BIG CE90 & LE90, and ROC-AUC + Youden's J.
- **Land Cover Change Detection (`geokit gp change`)**: Two-epoch polygon overlay (`KLAS_T1`, `KLAS_T2`, `PERUBAHAN`, `AREA_HA`) plus transition matrix tables.

## [2.8.0] - 2026-11-27

### Added
- **Multi-Sensor Remote Sensing (`geokit raster composite` & expanded `raster index`)**:
  - RGB composites (`true-color`, `cir`, `urban`, `agriculture`, `land-water`, `geology`, `sar`) for Landsat 5/7/8/9, Sentinel-1/2, PlanetScope, and SPOT + optional `--aoi` & `--epsg`.
  - Expanded `raster index` to 15 spectral indices (`mndwi`, `evi`, `bsi`, `ndre`, `vari`, `exg`, **LST °C**, and relative water-quality `ndti`, `nsmi`/`tss`, `ndci`/`chla`) + direct `--multiband --sensor` stack inputs.

## [2.7.0] - [2.7.2] - 2026-11-27

### Added & Improved
- **BIG Topology Suite (`geokit topo check|fix`) + 20th MCP Tool (`geokit_topo`)**: Overlaps, interior gaps, sliver elimination, line dangles/crossings, duplicate geometry cleanup, and `--strict` CI exit codes.
- **Fundamental Vector & Raster Tools**: `gp select`, `export-table`, `join` CSV, `split`, `clean-fields`, `define-crs`, `flatten-2d`, `explode`, `centroid`, `multi-buffer`, `thiessen`, `near`, `eliminate`, `delete-duplicates`, `raster align`, `extract-points`, `morphometry` (TWI/TPI/Curvature), `georef` (QGIS `.points`/CSV + RMSE), GPX/KMZ conversion, DMS `xy2shp`, lossless LZW GeoTIFF default, `<out>.geokit.json` provenance, and DGN95 TM-3° BPN native projection support.
- **Modularized Add-In & 3-Layer Error Handling**: Split `arcobjects.py` into `com_core.py`, `symbology.py`, `layout_perkabig.py`; added preflight bundle/lock/field validator, ArcPy error hints, rotating logs, `--verbose`/`--quiet`.

## [2.6.1] - [2.6.2] - 2026-11-27

### Added & Hardened
- **Data Safety & Security Hardening**: Safe Mode default (`overwrite = false`), AST Safe Math evaluator in `calc-field`, strict `gp_run` allowlist, anti-XSS HTML escaping, localhost TCP auth token + 10 MB payload cap, workspace confinement (`GEOKIT_WORKSPACE_ROOT`), `GEOKIT_MCP_READONLY=1`, SHA-256 verified installers, and `COMPATIBILITY.md`.
- **PerKaBIG Cartography Polish**: A1/A0 paper sizes, Fisher-Jenks Natural Breaks (`--break-method jenks`), and 23-class Indonesian KLHK Land Cover palette (`--preset klhk`), default 300 DPI export.

## [2.6.0] - 2026-11-27

### Added
- **Persistent Hot-Worker ArcPy Daemon (`geokit daemon start|status|stop`) — 5×–15× Faster Multi-Step Geoprocessing!**:
  - Eliminates the ~8-second `import arcpy` cold-start penalty on every CLI/MCP invocation by keeping a lightweight detached local TCP worker warm in RAM (`127.0.0.1:9878` for ArcMap 10.x, `127.0.0.1:9879` for ArcGIS Pro, with automatic idle shutdown default `30 min`).
  - **100% transparent routing**: every existing `geokit gp`, `raster`, `hydro`, `qa`, `layout`, and `map` command automatically routes through the warm daemon when running, and falls back seamlessly to cold subprocesses when stopped (or with `GEOKIT_NO_DAEMON=1`).
- **Auto-Accelerated `geokit pipeline run`**:
  - Multi-step `pipeline.toml` workflows containing 2+ ArcPy steps now automatically spin up a temporary warm daemon once before Step 1 and shut it down cleanly at the end (`--no-hot` to opt out).
- **MCP Server (`19 tools`)**: Added `geokit_daemon` so AI agents can warm up ArcPy once at the start of a multi-step analysis session!
- **Automated Tests**: 17/17 tests passing (added `test_daemon_status_json_offline`).

## [2.5.0] - 2026-11-27

### Added
- **ArcGIS Pro 2.x / 3.x Live-UI TCP Bridge (`geokit live install-pro-bridge`)**:
  - Brings real-time `geokit live` & MCP `geokit_live` control (`ping`, `layers`, `layer-info`, `add`, `remove`, `rename`, `visible`, `definition-query`, `symbology`, `style` with native CIM symbology, `labels`, `zoom`, `order`, `select`, `clear-selection`, `export`, `save`, `tools`, `tool-usage`, `run-gp`) to **ArcGIS Pro 2.x / 3.x** using the exact same `127.0.0.1:9877` protocol as ArcMap!
  - Extracts `geokit_pro_bridge.py` plus a 1-click **`GeoKit_Live_Bridge.pyt`** Toolbox (`Start GeoKit Live Bridge` / `Stop GeoKit Live Bridge`) into `%USERPROFILE%\.geokit\pro\`.
- **1-Command Auto-Mosaic, UTM Reproject & AOI Clip for SRTM DEM (`geokit fetch dem --clip-aoi`)**:
  - `geokit fetch dem --aoi <batas.shp> --clip-aoi [--epsg 32749] --out <dir>` now automatically reuses cached `.hgt` tiles, mosaics multi-tile AOIs, auto-detects the AOI's UTM EPSG from `.prj`, reprojects to UTM, and clips strictly to the AOI boundary into `dem_aoi_clipped.tif`!
- **Native `.hgt` SRTM Raster Support**: Added `.hgt` to `RASTER_EXTS` in both the ArcGIS Pro and ArcMap batch runners so SRTM elevation tiles work directly with `gp info`, `gp project`, `gp clip`, `raster mosaic`, `raster terrain`, and `raster contour`.
- **MCP & Automated Tests**: Exposed `install-pro-bridge` on `geokit_live` and `clip_aoi`/`epsg` on `geokit_fetch`; added integration test `test_install_pro_bridge_extracts_script_and_pyt` (16/16 tests passing).

### Fixed
- **`geokit raster index --classes` RemapRange Overlap**: Fixed an off-by-0.001 boundary overlap in `cmd_raster_index` that triggered ArcPy `ERROR 010474` during N-class reclassification, and added automatic `AREA_HA` calculation on classified polygon output (`--polygon-out`).

## [2.4.0] - 2026-11-27

### Added
- **PerKaBIG Pro (`geokit live layout --template perkabig`)**:
  - **Official Dual Insets (`--inset-petunjuk` + `--inset-layer`)**: Renders side-by-side **`PETUNJUK LETAK PETA`** (blue BIG `#0070C0` frame) and **`DIAGRAM LOKASI`** (black frame) with automatic neutral gray styling (`#F3F4F6`/`#64748B`) and red `LocatorRectangle` extent indicators per Lampiran D PerKaBIG No. 3 Tahun 2016.
  - **Authentic PerKaBIG `U` North Arrow (`--north-style big|classic`)**: Draws the official Indonesian Gambar D.5 bold **`U`** + split black/white vector arrowhead via pure ArcObjects `PolygonElement` (default `big`, zero overlap at any DPI; optional `classic` compass rose).
  - **Clean RBI Dual-Grid Border Ticks**: In `--grid-mode dual`, the blue WGS84 geographic graticule renders crisp BIG Blue `#0070C0` border ticks + vertical DMS labels without cluttering the map face with extra crisscrossing lines.
- **Multi-Layer Interactive `geokit webmap`**:
  - Now accepts multiple `.shp`/`.geojson` layers (`geokit webmap lyr1.shp lyr2.shp lyr3.shp --field KELAS --out map.html`) and builds a floating **Layer Switcher with checkboxes**, smart per-layer styling (choropleth polygons, river blue lines, hollow dashed admin boundaries, haloed point markers), per-layer popups, opacity slider, and area bar chart.
- **`geokit fetch osm` IPv4 + User-Agent Hardening**: Forces IPv4 (`-4`) and sets a proper `User-Agent` header to prevent IPv6 blackhole hangs on Windows Overpass queries.

## [2.3.1] - 2026-11-27

### Fixed
- **PerKaBIG `KETERANGAN` Legend Spacing**: Rebalanced right-panel vertical allocations (`+1.35 cm` extra height for `KETERANGAN`) so multi-class legend headings sit cleanly below the Section 5 divider with zero overlap.
- **Automatic Neutral Inset Styling**: Layers added to the `Diagram Lokasi` inset DataFrame now automatically receive a clean neutral light-gray fill (`#F3F4F6`) and slate outline (`#64748B`, `0.55 pt`) so the red extent indicator box always stands out sharply.
- **Faster `geokit fetch osm` Failover**: Added `lz4.overpass-api.de` and `z.overpass-api.de` mirrors with a crisp `30 s` per-mirror timeout (`10 s` connect timeout).

### Tests
- Added native integration test `test_gp_summary_and_webmap_native` covering `geokit gp summary` (JSON + Markdown table export) and `geokit webmap` (standalone Leaflet HTML generation).

## [2.3.0] - 2026-11-26

### Added
- **PerKaBIG RBI Cetak Polish & Dual Grid (`--grid-mode utm|dms|dual`)**:
  - Upgraded PerKaBIG A4/A3 typography across all 7 right-panel sections (centered bold 3-line header `9.2/7.0/11.8 pt`, bold `40 pt` North Arrow + `9.0 pt` `SKALA 1 : N` + round `km`/`m` alternating scale bar with crisp `7.0 pt` labels, larger `6.8 pt` Projection/Author blocks, `7.0 pt` vertical L/R UTM labels).
  - Added `--grid-mode dual` (official BIG RBI Cetak dual grid: black UTM vertical L/R + blue `#0070C0` WGS84 DMS graticule!).
- **`geokit fetch` — Public Open GIS Data Downloader *(100% Native Rust, Zero ArcGIS Needed)***:
  - `geokit fetch osm --aoi <poly.shp|geojson> --layers road,river,building --out <dir>` — extracts WGS84 bbox automatically (built-in pure-Rust `.shp` + `.prj` UTM→WGS84 inverse Transverse Mercator!) and downloads OpenStreetMap layers via Overpass API straight into GeoJSON.
  - `geokit fetch dem --aoi <poly.shp|geojson> --out <dir>` — downloads & decompresses free 30m SRTM `.hgt` elevation tiles from AWS Terrain Tiles.
- **Remote Sensing, Contours & Class Summary Tables**:
  - `geokit raster index --type ndvi|ndwi|ndbi|savi|nbr --band-a <b1.tif> --band-b <b2.tif> --out <idx.tif> [--classes 5 --polygon-out <poly.shp>]`
  - `geokit raster contour <dem.tif> --interval 25 --out <kontur.shp> [--index-every 4]` (automatically computes BIG RBI `INDEX_KTR` index contour flag!).
  - `geokit gp summary <input.shp|.geojson> --group-by KELAS [--area-field AREA_HA] [--out <rekap.md|.csv|.html>]` — 100% native Rust millisecond class area & percentage tables ready for Word/Excel/Markdown reports!
- **`geokit webmap` — Single-File Interactive HTML WebMap *(100% Native Rust, Zero ArcGIS Needed)***:
  - `geokit webmap <input.shp|.geojson> --field KELAS --preset hazard-pastel --title "..." --out <map.html>` — converts any UTM or WGS84 shapefile/GeoJSON directly into a standalone Leaflet HTML webmap with basemap switcher (Satellite/OSM/Light/Topo/Dark), opacity slider, hover/click attribute popups, and a live class-area percentage bar chart.
- **MCP Server (`18 tools`)**: Added `geokit_fetch`, `geokit_webmap`, `geokit_summary`, plus `index`/`contour` on `geokit_raster` and `grid_mode` on `geokit_live`.

## [2.2.0] - 2026-11-26

### Added
- **Full PerKaBIG No. 3 Tahun 2016 Layout Engine (`geokit live layout --template perkabig`)**:
  - Supports **A4 Landscape (`29.7 × 21.0 cm`)** and **A3 Landscape (`42.0 × 29.7 cm`)** via `--paper a4|a3`.
  - Exact 7-section PerKaBIG Right Info Panel:
    1. 3-line Header (`--title`, BIG Blue `#0070C0` `--sheet-number`/`--subtitle`, bold `--region`)
    2. Side-by-side **North Arrow** (explicit `INorthArrow.Size`, zero overlap!) + **`SKALA 1 : N`** + **Metric Alternating Scale Bar (`m`/`km`)**
    3. Automatic **`DIAGRAM LOKASI` Inset Map** (`--inset-layer <provinsi.shp>`) creating a 2nd `MapFrame` with a red `LocatorRectangle` extent indicator!
    4. 3-line **Sistem Referensi Koordinat** (`Proyeksi`, `Sistem Grid`, `Datum Horizontal: SRGI 2013 / WGS 1984`)
    5. **Pembuat / Instansi & Hak Cipta** (`--author`, `--edition`, optional `--logo <logo.png>`)
    6. **`KETERANGAN`** (official PerKaBIG legend with multi-class layer headings, hidden field names & hillshade)
    7. **`SUMBER DATA DAN RIWAYAT PETA`** + official **`CATATAN`** disclaimer (`--note`)
  - **True Vertical Left & Right UTM Grid Labels** (`IGridLabel.LabelAlignment(Left/Right, False)` = vertical, 0 decimal places, compact PerKaBIG font, Tabel 5 intervals).

## [2.1.2] - 2026-11-26

### Improved
- **PerKaBIG Cartographic Polish**:
  - Metric **Kilometers (`km`)** alternating scale bar (`IScaleBar.put_Units(10)`, `Divisions=2`, `Subdivisions=2`) instead of default `Miles`.
  - **Clean Round UTM Grid** (`FixedOrigin=True`, `XOrigin=0`, `YOrigin=0`, **0 decimal places** via `FormattedGridLabel` + `NumericFormat`) with **vertical Left/Right axis labels** and a wider `1.2 cm` gutter before the Right Info Panel so grid numbers never overlap `LEGENDA`.
  - **True Bold Map Title** (`IFont.put_Bold`) + balanced vertical spacing between Title/Subtitle and North Arrow (zero overlap).
  - **Smart Legend Headings**: automatically hides raw attribute field names (`ShowHeading=False`) while showing clean layer titles (`ShowLayerName=True`) for multi-class layers (`Tingkat Kerawanan`).
  - **Tighter Proportional Framing**: added intermediate standard scales (`1:125.000`, `1:300.000`, `1:350.000`, `1:400.000`, `1:750.000`) with `8%` padding so study areas fill ~80% of the MapFrame cleanly.

## [2.1.1] - 2026-11-26

### Fixed
- **ArcMap Live PerKaBIG Layout COM Fix**: Replaced `IGraphicsContainer.FindFrame` raw-pointer call (which expects a COM `VARIANT`) with direct `IMapFrame` detection via `IGraphicsContainer.Next`, and corrected `IPage.put_Units` to `8` (`esriCentimeters` instead of `9` = `esriMeters`) so A4 Landscape sheets render at true `29.7 × 21.0 cm` and export in seconds.
- **Spatial Interpolation Mask Clipping**: `geokit raster interpolate --mask <aoi>` now explicitly applies `ExtractByMask` after IDW/Spline/Kriging so output surfaces are cleanly clipped to polygon boundaries in ArcMap 10.x (where `Idw` ignores `arcpy.env.mask`).

## [2.1.0] - 2026-11-26

### Added
- **One-Command PerKaBIG A4 Landscape Layout Builder (`geokit live layout --template perkabig`)**:
  - Automatically constructs a clean publication-grade A4 Landscape (`29.7 × 21.0 cm`) Indonesian PerKaBIG layout via ArcObjects COM: 70% Left MapFrame with **UTM `MeasuredGrid`** & 12–14% framing margin + standard scale snapping, and 28% Right Info Panel with neatly boxed **Title/Subtitle**, **North Arrow**, **Alternating Scale Bar + Ratio**, **Clean Legend** (auto-hiding `hillshade`/`Basemap`), and **CRS + Source**.
- **True Cartographic Dashed & BIG Admin Boundary Lines (`CartographicLineSymbol` + `Template`)**:
  - Upgraded `geokit live style --outline-style` to support crisp thick dashes and Indonesian BIG administrative boundary patterns (`dash`, `dot`, `dashdot`, `admin-kab`, `admin-kec`, `admin-desa`) at any width.
- **Label White Halo, TOC Layer Rename, & Smart Zoom Framing**:
  - `geokit live labels --halo true --font-size 8.5` applies white halo masks (`ITextSymbol` + `IMask`) for crisp readability over dark fills.
  - `geokit live rename <layer> --name "Tingkat Kerawanan Banjir"` cleans up layer names in TOC & Legend.
  - `geokit live zoom <layer> --padding 0.12 --scale auto` adds breathing room and snaps to standard cartographic scales (`1:25k`, `1:50k`, `1:100k`, `1:250k`, etc.).
- **Scientific Raster Analysis Trio (`ArcGIS Pro` & `ArcMap 10.x` Spatial Analyst)**:
  - `geokit raster reclass` (reclassify continuous raster + optional `--smooth` `MajorityFilter`).
  - `geokit raster weighted-sum` (multi-raster weighted overlay + optional `--classes 5 --polygon-out` export).
  - `geokit raster interpolate` (`idw`, `spline`, `kriging` point-to-raster surface interpolation with `--cell-size` & `--mask`).

## [2.0.2] - 2026-11-26

### Fixed
- Fixed ArcObjects COM `QueryInterface` pointer casts in `Install/arcobjects.py` (`IID_ISymbol`, `IID_IFeatureRenderer`, `IID_IColor`, `IID_ILineSymbol`, `IID_IColorRamp`) so attaching custom renderers & symbols inside ArcMap 10.1–10.8 never causes an access violation.

## [2.0.1] - 2026-11-26

### Fixed
- Added Add-In `Install/` directory to `sys.path` inside `geokit_addin.py` so `arcobjects.py` always imports reliably inside ArcMap 10.1–10.8's embedded Python runtime.

## [2.0.0] - 2026-11-26

### Added
- **Zero-Dependency Native ArcObjects COM Cartography Engine (`Install/arcobjects.py`) for ArcMap 10.1–10.8**:
  - Breaks past `arcpy.mapping`'s read-only symbology restrictions directly in-process via pure-Python `ctypes` COM vtables (no `comtypes`, no `pywin32`, no `.lyr` template hacks, and no `GK_CODE` helper fields!).
  - **Unlimited-Class `UniqueValueRenderer` (`--mode unique`)**: dynamically renders **2, 3, 5, 7, 15, or 50+ classes** directly on any field with smooth RGB interpolation across modern palettes (`hazard`, `hazard5`, `hazard-pastel`, `viridis`, `blue`, `earth`, `terrain`, `category`) or custom hex stops (`--colors "#hex1,#hex2,..."`), with zero junk legend slots.
  - **Graduated Numeric Breaks (`--mode graduated`)**: automatic `quantile` or `equal`-interval `ClassBreaksRenderer` with configurable `--classes-count N`.
  - **Full Line, Point & Boundary Styling (`--mode single`)**: `--preset stream` (cartographic blue rivers), `--preset road`, `--preset boundary` (hollow fill + dashed/solid dark outline), `--preset point` (white-halo markers), plus custom `--color`, `--width`, `--size`, `--marker`, `--outline-color`, `--outline-width`, `--outline-style`, and `--hollow`.
  - **Raster Stretch Color Ramps (`--mode raster`)**: direct `IRasterStretchColorRampRenderer` + `IMultiPartColorRamp` (CIELAB smooth gradients) for DEM, Slope, and continuous raster layers!
  - **Layout Legend Cleanup (`geokit live layout --hide-legend`)**: automatically removes background layers (e.g. `hillshade`, `Basemap`) from Layout Legends via `ILegend.RemoveItem`.

### Fixed
- Fixed Windows MSVC debug CI stack overflow by running CLI execution on a 32 MB stack thread (`src/main.rs`) and parsing MCP tool schemas via `serde_json::from_str` (`src/commands/mcp.rs`).

## [1.7.0] - 2026-11-26

### Added
- **Publication-Grade Automatic Cartography (`geokit live style` & `geokit map style`)**:
  - Built-in borderless color presets: `hazard` (Green `#2E7D32` → Yellow `#FBC02D` → Red `#D32F2F`), `hazard5` (5-class RdYlGn), `blue`, `earth`, and `category` (12-class ColorBrewer) with configurable `--transparency` and automatic severity sorting (`Rendah / Sedang / Tinggi`, `Low / Medium / High`).
  - Embeds 5 zero-outline ArcMap 10.x `.lyr` templates directly inside `geokit.exe` (`styles/arcmap/*.lyr`) — works on every ArcMap 10.1–10.8 installation with zero external Python packages!
  - Pure `arcpy.mp` CIM styling for ArcGIS Pro (`.aprx`) via `geokit map style`.
- **Live Layer Stacking & Layout Automation**:
  - `geokit live order <layer> --position top|bottom` to arrange layers cleanly (e.g. streams above hazard polygons).
  - `geokit live layout [--view layout|data] [--title ...] [--subtitle ...] [--source ...] [--zoom-layer ...]` and `geokit layout update <aprx|mxd>` for automated title/subtitle/source updates and map frame zooming.

### Fixed
- `geokit gp run` and `geokit live run-gp` now accept negative numeric arguments (e.g. `"-50 50 5;..."`) directly without requiring `--`.
- Added `arcpy.gp.<tool>` fallback in `gp run` / `live run-gp` so Spatial Analyst tools such as `Reclassify_sa` work directly.
- Fixed ArcMap 10.x `gp calc-geom` `Describe().shapeType` errors when datasets live inside directories containing a dot (e.g. `.gemini`).

## [1.6.0] - 2026-11-26

### Added
- **Attribute & Raster Inspection (`geokit gp values`)**: inspect unique category values with frequency counts, NULL counts, and numeric/raster statistics (`min`, `max`, `mean`, `std`) across ArcGIS Pro and ArcMap 10.x (`--json` supported).
- **One-Command Scoring & Classification (`geokit gp classify`)**: classify or score any attribute field into a new score/class column using category mappings (`"Hutan=1;Sawah=3"`) or numeric ranges (`"<=8:1;8-15:2;>15:3"`), with automatic output field type inference (`LONG`, `DOUBLE`, `TEXT`).
- **Safe Expression Field Calculator (`geokit gp calc-field`)**: compute weighted overlay totals and math formulas (e.g. `"0.4 * SKOR_LERENG + 0.3 * SKOR_TANAH + 0.3 * SKOR_HUJAN"`) via `arcpy.da.UpdateCursor` without CLI quote-escaping bugs.
- **Multi-Layer Overlay (`geokit gp union`)**: union 2+ polygon layers (or an entire folder/`.gdb`) into a single combined feature class for multi-parameter hazard/suitability analysis.
- **Built-in AI GIS Playbooks (MCP Prompts + `AGENT_GUIDE.md`)**: added standard MCP `prompts/list` & `prompts/get` support to `geokit mcp` with 3 end-to-end GIS SOP workflows (`peta_kerawanan`, `peta_persebaran`, `analisis_das`), plus [AGENT_GUIDE.md](AGENT_GUIDE.md).

## [1.5.1] - 2026-11-26

### Improved
- **Smart `geokit live add` Path Resolution**:
  - Passing a **folder** now automatically discovers and adds all `.shp`, `.tif`, `.tiff`, `.lyr`, `.img`, `.ecw`, and `.jp2` layers inside it (instead of failing with `CreateObject Layer invalid data source`).
  - Automatically resolves **missing file extensions** (e.g. `...\ADM_JAWA_TENGAH_KEC` → `...\ADM_JAWA_TENGAH_KEC.shp`) when Windows hides extensions.
  - Automatically normalizes accidental Windows Explorer copy-paste prefixes (e.g. `Lokal Disk (D:)\...` / `Local Disk (D:)\...` → `D:\...`).
  - Fixed `.gdb\<feature_class>` virtual paths being rejected by OS file-existence checks, and added a clear usage hint when a `.gdb` folder itself is passed.

## [1.5.0] - 2026-11-26

### Added
- **CSV / XY Table to Point Dataset (`geokit gp xy2shp`)**: convert tabular CSV files with X/Y (or Lon/Lat) columns straight into `.shp`, `.gpkg`, or `.gdb` point feature classes via ArcGIS Pro, ArcMap 10.x, or GDAL (`--x-field`, `--y-field`, `--epsg`).
- **Batch Vector Format Converter (`geokit gp convert`)**: convert single files, folders, or `.gdb` feature classes across `shp`, `gpkg`, `geojson`, `kml`, and `fgb` (FlatGeobuf), automatically leveraging GDAL where needed.
- **Spatial Quality Assurance Checker (`geokit qa`)**: inspect vector/raster datasets for CRS uniformity (`--expected-epsg`), invalid geometries (`CheckGeometry`), required NULL/empty attribute fields (`--check-nulls`), and optional polygon self-overlaps (`--check-overlaps`) via ArcGIS Pro or ArcMap 10.x.
- **Standalone Workspace Inventory Report (`geokit report`)**: native Rust (no ArcGIS needed) report generator exporting clean `.html`, `.md`, or `.json` inventories of all datasets, sizes, health flags, and `.lock` clutter.
- Added `geokit_qa` and `geokit_report` MCP tools and wired `xy2shp`/`convert` into `geokit_gp` (now **15 MCP tools** total).

## [1.4.0] - 2026-11-26

### Added
- **Future-Proof ArcGIS Pro / ArcMap Tool Discovery & Execution**: `geokit gp tools [pattern]`, `geokit gp tool-usage <tool>`, and `geokit gp run <tool> [args...]` with automatic extension checkout (`Spatial`, `3D`, `Network`, `ImageAnalyst`, `GeoStats`, `Tracking`, `Business`) — automatically supports every new tool added in future ArcGIS Pro 3.x/4.x updates without updating `geokit`.
- **ModelBuilder Python Toolbox Generator (`geokit toolbox create`)**: generates ModelBuilder-ready `.pyt` toolboxes with GUI parameters (`das`, `batch-prep`, and `blank` templates).
- **Declarative Pipeline Runner (`geokit pipeline init` & `geokit pipeline run`)**: text-based ModelBuilder workflows defined in `pipeline.toml` with `--dry-run` support.
- **Advanced `.aprx` Automation**: `geokit layout map-series` (batch export ArcGIS Pro Spatial Map Series) and `geokit map add-layer` (add dataset + optional `.lyrx` symbology to `.aprx`).
- Added `geokit_toolbox` and `geokit_pipeline` MCP tools (now 13 MCP tools total).

## [1.3.0] - 2026-11-26

### Added
- **Full ArcToolbox AI Discovery & Execution**: added `geokit live tools <keyword>` (`arcpy.ListTools`) and `geokit live tool-usage <tool>` (`arcpy.Usage`), plus automatic extension checkout (`Spatial`, `3D`, `Network`, `GeoStats`, `Tracking`) in `geokit live run-gp`.
- **Live ArcMap Cartography & Inspection**: added `layer-info` (fields, CRS, feature count, sample rows), `definition-query`, `symbology` (apply `.lyr` style live), `labels` (toggle & set field), and `save` (`.mxd`).
- **Instant Live Repaint**: added `newDocument` / `openDocument` hooks and Win32 `RedrawWindow` repaint so layers appear immediately without pressing `F5`.
- **Universal ArcMap 10.1–10.8 Detection**: `geokit live install-addin` now also scans `%APPDATA%\ESRI\Desktop10.*`, supporting custom drive installations (e.g. `D:\`).
- Complete MCP client setup guides (Claude Desktop, Antigravity, Cursor, Claude Code, Codex) in `README.md` and `README.id.md`.

### Fixed
- Renamed hydrology shapefile outputs (`04_streams.shp` -> `streams.shp`, `04_basins.shp` -> `basins.shp`, `05_watershed.shp` -> `watershed.shp`) to avoid ArcMap 10.x `arcpy.Describe().shapeType` errors on digit-prefixed shapefiles.

## [1.2.2] - 2026-11-26

### Fixed
- `geokit live install-addin` now writes the exact `<AddinFolder Path="..."/>` schema into ArcMap's per-user `%APPDATA%\ESRI\Desktop10.x\AddInFoldersList.xml` (no admin rights required, works with OneDrive & all Windows locales).
- Fixed `Config.xml` manifest casing (`Config.xml`), version format (`1.0`), and bundled 16×16 icon inside `geokit-arcmap.esriaddin`.
- Fixed duplicate raster layer insertion when adding `.tif` rasters via `geokit live add`.

## [1.2.1] - 2026-11-26

### Fixed
- `geokit live install-addin` now extracts `geokit-arcmap.esriaddin` into `%USERPROFILE%\.geokit\addins` and registers it in ArcMap's official `HKCU\Software\ESRI\Desktop10.x\Settings\AddInFolders` registry key — avoiding OneDrive cloud-placeholder and Windows Controlled Folder Access failures on localized Windows systems.

## [1.2.0] - 2026-11-26

### Added
- **ArcMap 10.x Live-UI Bridge (`geokit-arcmap.esriaddin` + `geokit live` + MCP `geokit_live`)**: real-time control of an open ArcMap window (like QGIS MCP!) over localhost TCP (`127.0.0.1:9877`) using main-thread `SetTimer` dispatch.
- One-command installer: `geokit live install-addin` writes the embedded `.esriaddin` directly into `Documents\ArcGIS\AddIns\Desktop10.x`.
- Live commands: `ping`, `layers`, `add`, `remove`, `visible`, `zoom`, `select`, `clear-selection`, `export`, and `run-gp` (auto-adds GP output straight onto the active map).

## [1.1.0] - 2026-11-26

### Added
- Full **ArcMap 10.x (Python 2.7)** feature parity: added `raster mosaic`, `raster terrain`, `raster zonal-stats`, `hydro delineate`, and `hydro basin` to `scripts/arcmap_runner.py`.
- Smart `--engine auto` fallback order: **ArcGIS Pro → ArcMap 10.x → GDAL**, so ArcMap-only users never need to pass `--engine arcmap` manually.
- Added `arcmap` engine option to `geokit_raster` and `geokit_hydro` MCP tools.

## [1.0.0] - 2026-11-26

### Added
- `geokit.toml`: added `arcgis.arcmap_python` and `defaults.engine` options.
- `geokit doctor`: now displays active `geokit.toml` configuration status.
- Automatic `.mxd` directory detection for `layout` and `map` commands (routes to ArcMap 10.x when a folder contains `.mxd` projects without `.aprx`).
- Cross-platform Release workflow now builds Windows (`x86_64`), Linux (`x86_64`), and macOS Apple Silicon (`aarch64`) binaries with `SHA256SUMS.txt`.
- Repository governance: `CHANGELOG.md`, `CONTRIBUTING.md`, monthly Dependabot updates, and GitHub Issue templates.
- Committed `Cargo.lock` for reproducible CLI builds.

### Fixed
- Removed plain `.json` from `VECTOR_PRIMARY_EXTS` so non-GIS files like `package.json` are never moved by `geokit organize` (`.geojson` remains supported).

## [0.5.0] - 2026-11-26

### Added
- Built-in Model Context Protocol (MCP) JSON-RPC 2.0 server (`geokit mcp`) over `stdio` exposing 10 GIS tools.
- Full ArcMap 10.x (`.mxd` / Python 2.7) backend (`--engine arcmap`) for geoprocessing, MXD layout export, and broken-link detection/repair.

## [0.4.0] - 2026-11-26

### Added
- `geokit raster` toolkit: `mosaic`, `terrain` (slope/aspect/hillshade via ArcGIS Spatial Analyst or GDAL `gdaldem`), and `zonal-stats` to CSV/DBF.
- `geokit hydro` watershed (DAS) pipelines: `delineate` (`Fill` -> `FlowDirection` -> `FlowAccumulation` -> `Streams` -> `Watershed`) and `basin`.

## [0.3.1] - 2026-11-26

### Fixed
- Isolated `PROJ_DATA`, `PROJ_LIB`, and `GDAL_DATA` when invoking QGIS-bundled GDAL on Windows to prevent `proj.db` version conflicts with PostgreSQL/PostGIS.

## [0.3.0] - 2026-11-26

### Added
- Batch overlay geoprocessing: `gp intersect`, `gp erase`, and `gp spatial-join`.
- Cross-platform GDAL / QGIS CLI backend (`--engine auto|arcgis|gdal`) with automatic QGIS detection on Windows.

## [0.2.0] - 2026-11-26

### Added
- `geokit init` & `geokit.toml` project configuration (custom folder names, default EPSG, default DPI/format, custom `propy.bat`).
- `geokit layout list` and `geokit layout export` for batch `.aprx` layout export (PDF/PNG/JPG).
- `geokit map broken-links` and `geokit map fix-links` for `.aprx` data source diagnostics and repair.

## [0.1.0] - 2026-11-26

### Added
- Native Rust spatial data hygiene commands: `doctor`, `audit`, `organize`, `sanitize`, and `clean` (bundle-safe for shapefiles, rasters, and `.gdb`).
- Single-startup ArcGIS Pro (`arcpy`) batch geoprocessing: `gp info`, `project`, `clip`, `merge`, `pack`, `unpack`, `repair`, `buffer`, `dissolve`, and `calc-geom`.
