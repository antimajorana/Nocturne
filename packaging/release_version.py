"""Choose an increasing release number for MSI, APK and Apple bundles."""
import re
import sys


def parse(version):
    if not re.fullmatch(r"(?:0|[1-9][0-9]{0,2})(?:\.(?:0|[1-9][0-9]{0,2})){2}", version):
        raise ValueError("use a numeric major.minor.patch without leading zeroes")
    major, minor, patch = (int(field) for field in version.split("."))
    if major > 255 or minor > 255:
        raise ValueError("major and minor must fit the Windows Installer version fields")
    return major, minor, patch


def choose(highest, requested=""):
    current = parse(highest)
    if not requested:
        major, minor, patch = current
        requested = f"{major}.{minor}.{patch+1}"
    if parse(requested) <= current:
        raise ValueError("the requested release must be newer than the latest published version")
    return requested


if __name__ == "__main__":
    try:
        print(choose(*sys.argv[1:]))
    except ValueError as error:
        sys.exit(str(error))
