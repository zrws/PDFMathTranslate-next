# Brayer library

The source is from [Snowyyyyyy1/brayer at d45e648](https://github.com/Snowyyyyyy1/brayer/tree/d45e6480f967d2ef297143c93582a11942a15f87).
This is the revision used by the earlier desktop preview. The library is vendored
to support offline builds and the local desktop adaptations. Its standalone
executables and CLI/server modules are omitted. The workspace owns the lockfile.
See LICENSE-MIT, LICENSE-APACHE and NOTICE for upstream terms and attributions.

## Additional sources

The application distributes this adapted build under AGPL-3.0-only.
The upstream library retains its original dual license. The explicit
font rule in [font_rule.rs](src/engine/text_engine/font_rule.rs) is a
Rust adaptation of the classification from the BabelDOC contributors,
[version 0.6.2](https://pypi.org/project/BabelDOC/0.6.2/), module
`babeldoc.format.pdf.document_il.utils.formular_helper`, AGPL-3.0.
See [the application license](../../../../source/LICENSE).

## Desktop integration

The unmodified library subset and the local changes are separate commits in
the development history. The real-page tests use the original sample, scan
and math fixtures from the same upstream revision. The TeX source accompanies
the math PDF. Run the engine tests from desktop/RustHost with
`cargo test --locked -p brayer --lib --release -- --test-threads=1`. One
upstream renderer timing assertion assumes an optimized, lightly loaded CPU.

The desktop application uses this library through its Rust service. Changes
in this tree include the following.

- The PDF lexer and reader retain immutable ranges of a shared input buffer.
  With `paged-input` the parser snapshots files of at least 32 MiB in a
  private temporary file. Decoders and writers map short-lived windows
  of the immutable copy. Editing a stream detaches its bytes. The writer compresses large streams into
  the output, checks dictionary and byte equality before sharing resources
  and writes the original page and the translated page using common resources.
- A per-document worker supplies validated settings, pinned assets, layout
  cache hooks, translation and terminology clients, and cancellation. Reading
  and translating pages is bounded by the worker resource policy. The library
  accepts the external translator directly and emits progress to the host.
  User glossaries of at least 1 MiB are indexed with a shared UTF-8
  buffer and sorted offsets. Smaller glossaries and automatically
  extracted terms use a shared Aho-Corasick matcher.
- Formula and style spans, short lines, table cells, line numbers, graphic
  decorations, rotations, OCR, bidirectional text, complex-script shaping,
  fonts, page selection, terminology and optional remote layout are adapted
  for the desktop workflow. The native service handles final document
  navigation, watermark versions and publication. Numeric references and
  URLs are protected in prose. Leading footnote numbers remain at their
  source coordinates. Opaque axis-aligned Type 1 shadings reuse horizontal
  grid samples in fixed-size tiles. Numeric cells with measurement units
  keep their original positions. The PDF interpreter respects the
  document's default optional content settings, including nested visibility
  expressions. The translator checks for suspicious echoes and truncated
  prose before caching responses. Inline math in ordinary text fonts
  is detected across style runs. Original source strings resembling
  protocol markers are protected separately. Only visible text is
  considered for native translation and terminology extraction. The
  checks handle common opaque rectangular covers, text rendering modes
  and alpha, not arbitrary PDF compositing or secure redaction.
- The worker can release OCR and page analysis sessions after the final
  read, without waiting for model replies, typesetting or PDF assembly.
  Repeated large streams compare in windows over the immutable snapshot.
  Content arrays are joined without retaining extra raw copies.
- The renderer clips off-page images early and limits the decoded image
  cache by total pixel count. Eligible opaque RGB and grayscale scans use
  horizontal bands. Unfiltered data uses source windows. Flate streams
  are length checked and inflated into rolling rows. Sequential JPEG can
  use scanline decoding. For supported progressive images, the banded
  renderer uses the component planes from zune-jpeg 0.5.19 and matches
  its integer chroma interpolation and color rounding. Recheck pixel
  equivalence against the ordinary decoder when updating that dependency.
  Unusual sampling, masking and color conversion use the general renderer.
  See [scan.rs](src/render/canvas/scan.rs) and
  [the preview comparison](../../../../tests/native/rust-render-memory.py).
- ONNX Runtime is loaded dynamically. CPU inference is selected in the
  desktop worker. Thread counts, lookahead and OCR image dimensions are
  bounded. The optional runtime, model and font licenses are documented
  separately in [the distribution notices](../../../../build/RUST_NOTICES.md).

The mixed-width Type 0 reader uses the Adobe CMaps under
[LICENSE-ADOBE-CMAP](LICENSE-ADOBE-CMAP). Recreate the embedded data using
`python3 build/rust-cmaps.py /usr/share/poppler/cMap` from the repository
root with poppler-data 0.4.12. The only inputs are the Adobe cMap files
and the encoding names in the historical asset manifest. The 144 named maps
plus Identity-H and Identity-V cover that manifest. Five Unicode collections
allow text extraction without explicit ToUnicode streams. Vertical writing
remains in the original language, consistent with BabelDOC 0.6.2.

Do not apply the historical preview patch to this source. Review changes to
the shared PDF reader against the vendor tests and the application tests in
[tests/native](../../../../tests/native) before replacing this revision.
