"""Check App Store provisioning for the exact bundles and distribution identity."""

import argparse
import datetime as dt
import hashlib
import plistlib


def validate(profile, bundle_id, team_id, identity):
    entitlements = profile["Entitlements"]
    app_id = entitlements.get("application-identifier", "")
    prefix, _, suffix = app_id.partition(".")
    if suffix != bundle_id or prefix not in profile["ApplicationIdentifierPrefix"]:
        raise ValueError(f"An explicit provisioning profile for {bundle_id} is required.")
    if (
        entitlements.get("com.apple.developer.team-identifier") != team_id
        or team_id not in profile["TeamIdentifier"]
    ):
        raise ValueError(f"The profile for {bundle_id} belongs to a different signing team.")
    if (
        "iOS" not in profile["Platform"]
        or entitlements.get("beta-reports-active") is not True
        or entitlements.get("get-task-allow", False) is not False
        or "ProvisionedDevices" in profile
        or profile.get("ProvisionsAllDevices", False)
    ):
        raise ValueError(f"An iOS App Store distribution profile is required for {bundle_id}.")
    expires = profile["ExpirationDate"].replace(tzinfo=dt.timezone.utc)
    if expires <= dt.datetime.now(dt.timezone.utc):
        raise ValueError(f"The profile for {bundle_id} has expired.")
    certificates = {
        hashlib.sha1(certificate).hexdigest().upper()
        for certificate in profile["DeveloperCertificates"]
    }
    if identity not in certificates:
        raise ValueError(f"The profile for {bundle_id} does not authorize the distribution identity.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", type=argparse.FileType("rb"))
    parser.add_argument("bundle_id")
    parser.add_argument("team_id")
    parser.add_argument("identity")
    args = parser.parse_args()
    try:
        with args.profile as source:
            profile = plistlib.load(source)
        validate(profile, args.bundle_id, args.team_id, args.identity)
    except (KeyError, AttributeError, TypeError, plistlib.InvalidFileException):
        parser.exit(1, f"Invalid provisioning profile for {args.bundle_id}.\n")
    except ValueError as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
