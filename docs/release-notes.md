# Fairway XMP 0.2.2

- Update PHP to 8.2.37, 8.3.38, 8.4.29, 8.5.14 and 8.6.1. PHP 8.5 remains the default for websites, the CLI and Composer.
- Update MySQL to 9.7.4.1 LTS, Nginx to 1.30.9, Composer to 2.11.4 and Mailpit to 1.35.1. Keep phpMyAdmin 5.2.3 and fnm 1.39.0.
- Update the bundled macOS OpenSSL libraries to 3.5.10 and 4.1.1. Pin the Windows Visual C++ redistributable to Microsoft’s versioned download for 14.52.37025.
- Keep Terminal accessible during database requests and defer the first shell launch until the request finishes.

Windows Authenticode signing remains deferred; desktop updater payloads retain their existing cryptographic signatures. Mac distribution builds remain Developer ID signed and notarized. Linux updates remain manual.

## Supported platforms

- Windows 10 22H2 or Windows 11, x64.
- macOS 15 or later on Apple Silicon.
- Linux x86_64 with glibc 2.35 or newer.

## Verification

Published from [candidate run 51416539507](https://github.com/eimg/fairway-xmp/actions/runs/51416539507), commit `bd8e7ca8966b1db244bdb44e97cf69b06fa0c0a0`. Installer lifecycle checks passed on all three platforms. Desktop updater checks passed on macOS and Windows. Linux updates remain manual.
