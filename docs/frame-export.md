# Frame export

Build with cargo build --locked -p refwork-verify, then run:

~~~sh
refwork-verify frame-export --rom <cartridge-file> --map <feature-map.yaml> --padlog <padlog> --out <rows.jsonl> [--frames <n>]
~~~

Supply the cartridge and map at runtime. Replay starts from power-on. Frame zero
is the state after the first completed frame. Omitted or zero --frames uses
the padlog length; a positive override holds the last pad beyond the recording
(or zero for an empty padlog). The padlog's advisory cartridge hash is ignored.

Each compact JSONL row has these keys, in order:

| Key | Meaning |
| --- | --- |
| frame | Zero-based u64 frame number |
| proj_hash | Platform canonical stable projection, lowercase BLAKE3-256 hex |
| feat_digest | Digest of every decoded stable and volatile feature |
| wram_digest | Plain BLAKE3-256 of full work RAM, in address order |
| stable | Stable features, names sorted lexicographically |
| volatile | Volatile features, names sorted lexicographically |

Feature values are exact signed/unsigned integers, null when their guard is
false, or blake3:<hex64> for a bytes field's full-slice fingerprint. There are
no raw memory or framebuffer arrays. Signed values use sign extension; BCD
requires decimal nibbles and little-endian digit pairs.

A successful command publishes the rows atomically and prints exactly one
compact summary line with schema_version, frames, chain_hash, projection.
Version is 1; chain_hash equals double-run's chain_a for the same recording and
frame override. The projection identifier is
determinism.state-scorer.canonical.v1:<stable-layout-hex>.

The canonical algorithm is pinned to state-scorer revision
64b9084d7bc6628651a2cc15cc0852d130e41f78. Stable layout hashes the ASCII domain
determinism.state-scorer.stable-layout.v1, every declared region's name/size
in authored order, then every stable field's name, region, offset, type name,
and bytes width in authored order. Strings have a u32 little-endian UTF-8
length prefix, sizes/offsets are u64 little-endian and bytes width is u16
little-endian. Canonical identity hashes the ASCII domain
determinism.state-scorer.canonical.v1, the raw layout digest and the stable
fields' raw slices in authored order. Validity and discretization do not change
these raw bytes.

The feature digest hashes ASCII refwork.frame-export.features.v1 followed by
compact JSON with stable then volatile, containing precisely the sorted
maps in the row. Framebuffer changes affect the replay chain but none of the
three row digests. Decoded null masks mean feature equivalence need not strictly
refine canonical equivalence.

The exporter validates original integer literals, duplicate regions, all read
bounds and guard inputs before replay. Only work-RAM reads are available.
Runtime validation is not universal scorer acceptance: scorer compilation
additionally checks capture layout coverage, overlap/packing limits and its
scoring/discretization rules. Independent compiled vectors pin hash equality;
the exporter adds no scorer runtime dependency.

A malformed valid BCD value or required guard input stops export, identifying
only frame and declared feature name. A stable valid_when guard can mask a
transient invalid payload, provided that payload is not itself needed by a
guard. Guards read raw decoded inputs independently of those inputs' own masks.
Unlike scorer service decoding, masked invalid BCD need not be decoded here;
this reproduces canonical_hash on its raw bytes without asserting service
acceptance of the state.

Usage/map/padlog/cartridge validation exits 2. Runtime, decode and I/O failures
exit 1 with sanitized diagnostics and no success summary. Output aliases to
inputs (including links) are rejected. Rows stream to an exclusively created file inside an adjacent private
staging directory, flushed/synced before atomic rename; ordinary failure
removes the staging artifacts and preserves any existing output. A crash orphan is not resumable.
If stdout fails after publication, the valid published rows remain.

Retain the summary with the rows, bound by external file digests and row count.
Graph import alone cannot authenticate the projection/layout identifier.
Compare recordings only with matching projection IDs. No over-merge pair
counter is included.

Generate synthetic inputs for a smoke test with:

~~~sh
cargo run --locked -p refwork-verify --example frame_export_fixture -- "$TRACE_FIXTURE_DIR"
~~~

The destination must not exist. See the canonical-vector fixture README for
the independent oracle command.

Inputs and the output parent directory must remain quiescent during export.
Library replay uses scoped work/video buffers reclaimed on success and failure.
