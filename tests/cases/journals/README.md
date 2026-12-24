# Journal fixtures

`committed-install.jsonl` is an independent example of installing a product without PATH edits. The plan has five effects, each with an intent and a completion marker, followed by one commit marker. The operation ID is the SHA-256 of `independent manifest`. Each `sha256` covers the compact sorted-key object with the `sha256` field removed, without a line feed. Each `prev_sha256` covers the entire previous line, including its line feed. The first line uses 64 zeroes for its preceding checksum.
