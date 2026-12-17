# Security Policy

## Supported Versions

Security fixes are prioritized for the latest
supported release.

## Reporting Vulnerabilities

Do not disclose security vulnerabilities
through public GitHub issues.

Use GitHub Private Vulnerability Reporting
when enabled.

Alternatively contact:

[SECURITY_CONTACT_EMAIL]

## Security Scope

Security-sensitive components include:

- Native audio capture
- Local WebSocket server
- Browser extension authentication
- Model downloads
- Model file validation
- BYOK credential storage
- Native FFI integrations

## Security Requirements

- Bind local services to loopback only.
- Authenticate browser extension clients.
- Validate WebSocket Origin.
- Validate incoming messages.
- Limit message sizes.
- Protect session credentials.
- Never log API keys.
- Never upload transcripts without authorization.

## Vulnerability Reports

Include:

1. Affected version.
2. Vulnerability description.
3. Reproduction steps.
4. Potential impact.
5. Suggested mitigation if available.

Do not include private user data.

## Disclosure

Please allow maintainers reasonable time
to investigate and prepare fixes before
public disclosure.
