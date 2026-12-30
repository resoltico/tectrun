# Security policy

Report suspected vulnerabilities privately through [Tectrun security advisories](https://github.com/resoltico/tectrun/security/advisories/new). Include the Tectrun and product release tags, exact asset names and digests, affected systems, and a minimal reproduction with synthetic data. Keep credentials and personal data out of the report.

Security fixes are delivered on the current stable Tectrun release line. Update to the latest fixed Tectrun release when an advisory applies. Product publishers should check the actual engine versions in their published bundles, since a product’s version and its bundled Tectrun version are independent.

When a bundled engine is affected, the product release owner verifies a fixed Tectrun publisher, reviews its Action SHA and builder tag pins, and builds and qualifies a replacement bundle. Publish it under a new immutable product tag. Associate the advisory with the affected and superseding product tags, and tell users how to acquire the verified saved installer or update as appropriate. Immutable assets remain available under their original tags. [Product release procedure](RELEASE.md#publish-a-product-release) · [Transition from Tectrun 0.4.1](RELEASE.md#transition-from-tectrun-041)
