# Downloads

Local Photo ships no model weights and no place names. A few features need one of these files, and
the app can fetch it when you ask. This page says what is fetched, from where, and how it is checked.

## The rule

- A download starts only when you ask for it (a button or a menu command; a model's terms are shown
  first and must be accepted).
- Every file the app knows how to download by itself is an **asset of a release of Local Photo's own
  repository** (`https://github.com/Styx-Studios/Local-Photo/releases/download/<tag>/<file>`). The
  address is built from one constant, `RELEASES` in `crates/fetch/src/assets.rs`. No third-party
  server is contacted, and there is no fallback to the place a file was first published.
- Every such file has its size and SHA-256 written in the code. What arrives is checked against them
  before anything reads it; a file that does not match is deleted.
- When the release does not hold a file (it has not been published yet, for instance), the download
  fails and says so. Nothing is fetched from anywhere else.
- A file is mirrored only if its licence lets the project pass it on. Anything else is installed
  from a file you got yourself (**Install from file…** for AI Denoise, **Add a model file…** in
  Settings ▸ Faces, the model folder for SAM 3).

## What the app can download

| File | Used for | Size | Licence | Release |
|---|---|---|---|---|
| `face_detection_yunet_2023mar.onnx` (YuNet) | finding faces | 232 KB | MIT, Copyright (c) 2020 Shiqi Yu | `assets-1` |
| `glintr100.onnx` (AuraFace v1, fal) | recognising faces | 261 MB | Apache-2.0 | `assets-1` |
| `cities15000.zip`, `admin1CodesASCII.txt`, `countryInfo.txt` (GeoNames) | Fill Location from GPS | 3.5 MB | CC BY 4.0, "GeoNames, geonames.org" | `assets-1` |
| `rawdenoise-nind.dtmodel` (RawNIND UtNet2) | AI Denoise, only in builds with the `rawnind-model` feature (official releases are built without it) | 58 MB | GPL-3.0 | `assets-1` |

The model files are unchanged copies of what their authors published; the release carries each
licence text beside them and a `MANIFEST.json` with every file's source and SHA-256. The GeoNames
files are an unchanged copy of the dump of 2026-12-05 (GeoNames republishes its dump every day, so
the app pins one day's copy). To use a newer dump, put the three files in the `geonames` folder of
the settings folder yourself.

## What the app does not download by itself

- **SFace** (face recognition, OpenCV Zoo). The weights are labelled Apache-2.0, but what they were
  trained on is not documented and questions about it are unanswered upstream. The project does not
  pass the file on: get `face_recognition_sface_2021dec.onnx` from OpenCV Zoo and add it in
  Settings ▸ Faces. Local Photo recognises it by its SHA-256.
- **SAM 3** (AI masks). Meta's SAM License allows passing the weights on only under its own terms,
  with duties the distributor takes on; the checkpoint (3.4 GB) is larger than a release asset may
  be; and `facebook/sam3` on Hugging Face is gated. The app has no built-in location for it: see
  [ai-masks.md](ai-masks.md) for the model folder and for your own mirror list.

## Addresses you configure yourself

These are your choice, not the app's, and are used only when you set them:

- `LOCALPHOTO_SAM3_MIRRORS` or `models/sam3-mirrors.txt`: where to fetch SAM 3 from
  ([ai-masks.md](ai-masks.md)).
- `catalog.json` in the face models folder: your own recognisers, each with an address, a size and a
  SHA-256 you wrote ([faces.md](faces.md)).
- `LOCALPHOTO_SAM3_REMOTE`: a SAM 3 worker of your own on another machine ([ai-masks.md](ai-masks.md)).

## For maintainers: publishing the assets

The release that holds the assets is separate from the app's version releases. Its tag (`assets-1`)
is not a version, so the updater skips it; create it with `--latest=false` so it never becomes the
repository's "latest release". Upload each file under the name in the table, unchanged, with:

- `MANIFEST.json`: for each asset its name, where it came from (address pinned to a commit or a
  date), its size, its SHA-256 and its licence;
- the licence texts: `LICENSE-yunet.txt` (MIT, with the copyright line), `LICENSE-auraface.md`
  (Apache-2.0, as the model's repository has it), `GEONAMES-README.txt` (the dump's own readme, which
  states CC BY 4.0), and for a GPL file the GPL text, the tag of the source and the link to the
  original build.

The SHA-256 of each asset must equal the one in the code (`crates/faces/src/known.rs`,
`crates/geocode/src/lib.rs`, `crates/denoise-core/src/known.rs`): the app refuses anything else. A new
copy of a file (a newer GeoNames dump, a new model) goes into a **new** release (`assets-2`), and the
code that pins it names that tag; assets of a published release are never replaced.
