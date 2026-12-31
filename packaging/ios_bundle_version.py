"""One CFBundleVersion for the app, widget, distribution checks and sideload feed."""
import sys

from release_version import parse


def compute_bundle_version_from_semver(version: str) -> str:
    """Preserve historical builds and fit Apple's 4.2.2 digit limits from 1.0."""
    short = version.split("-", 1)[0].split("+", 1)[0]
    major, minor, patch = parse(short)
    if major == 0:
        # The last published beta, 0.1.0, shipped as build 1000.
        build = minor * 1000 + patch
        if not build:
            raise ValueError(f"bundle version must be positive for {version!r}")
        return str(build)

    # Count from 1.0.0 using the release selector's 256 minors and 1000 patches.
    # Split the counter at four decimal places so even 255.255.999 fits.
    count = ((major - 1) * 256 + minor) * 1000 + patch
    first, rest = divmod(count, 10000)
    second, third = divmod(rest, 100)
    return f"{1001 + first}.{second}.{third}"


if __name__ == "__main__":
    try:
        print(compute_bundle_version_from_semver(sys.argv[1]))
    except ValueError as error:
        sys.exit(str(error))
