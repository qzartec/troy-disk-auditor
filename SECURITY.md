# Security Policy

## Supported Versions

Security fixes are provided for the latest released version of Troy Disk Auditor.

## Reporting a Vulnerability

Please **do not** open a public GitHub Issue for security vulnerabilities.

Instead, report vulnerabilities privately via GitHub Security Advisories:
- Go to the repository's **Security** tab → **Advisories** → **Report a vulnerability**.

Please include:
- A clear description of the vulnerability and its impact.
- Steps to reproduce (or a minimal proof-of-concept).
- Affected version and platform (Windows / Linux).

We will acknowledge receipt as soon as possible and coordinate a fix before public disclosure.

## Security Architecture Highlights

- **No telemetry, local-first execution:** Troy Disk Auditor runs entirely locally with no analytics, background services, or outbound network connections.
- **Safe deletion safeguards:** The Collector prevents staging protected OS paths, normalizes Windows device/trailing-dot aliases, avoids traversing symlinks and NTFS junctions during removal, and enforces a cancellable 5-second countdown before deletion.
- **Third-party transparency:** Windows releases ship with `THIRD-PARTY-NOTICES.txt`, a CycloneDX SBOM (`sbom.cdx.json`), and verified SHA-256 manifests (`manifest.json`).
