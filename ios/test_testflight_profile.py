"""Exercise the App Store profile checks with decoded plist data."""

import datetime as dt
import unittest

from testflight_profile import validate

TEAM = "AAAAAAAAAA"
FINGERPRINT = "3DAA63AC2B370E24F3DAFA1465F9CAD7AB3D46AB"
APP = "io.github.antimajorana.nocturne"
WIDGET = f"{APP}.QuickNoteWidget"


def profile_for(bundle_id):
    return {
        "ApplicationIdentifierPrefix": [TEAM],
        "TeamIdentifier": [TEAM],
        "Platform": ["iOS"],
        "ExpirationDate": dt.datetime.now(dt.timezone.utc) + dt.timedelta(days=1),
        "DeveloperCertificates": [b"fixture certificate bytes"],
        "Entitlements": {
            "application-identifier": f"{TEAM}.{bundle_id}",
            "com.apple.developer.team-identifier": TEAM,
            "get-task-allow": False,
            "beta-reports-active": True,
        },
    }


class TestFlightProfileTest(unittest.TestCase):
    def test_explicit_distribution_profiles_for_app_and_widget(self):
        for bundle in (APP, WIDGET):
            with self.subTest(bundle=bundle):
                validate(profile_for(bundle), bundle, TEAM, FINGERPRINT)

    def test_rejects_wildcard_or_wrong_bundle(self):
        for profile in (profile_for("*"), profile_for(APP)):
            with self.assertRaisesRegex(ValueError, "explicit provisioning profile"):
                validate(profile, WIDGET, TEAM, FINGERPRINT)

    def test_rejects_wrong_team_or_certificate(self):
        profile = profile_for(APP)
        with self.assertRaisesRegex(ValueError, "different signing team"):
            validate(profile, APP, "BBBBBBBBBB", FINGERPRINT)
        with self.assertRaisesRegex(ValueError, "does not authorize"):
            validate(profile, APP, TEAM, "A" * 40)

    def test_rejects_expired_profile(self):
        profile = profile_for(APP)
        profile["ExpirationDate"] -= dt.timedelta(days=2)
        with self.assertRaisesRegex(ValueError, "expired"):
            validate(profile, APP, TEAM, FINGERPRINT)

    def test_rejects_non_store_distribution_profiles(self):
        for changes in (
            {"Platform": ["OSX"]},
            {"ProvisionedDevices": []},
            {"ProvisionsAllDevices": True},
        ):
            with self.subTest(changes=changes):
                profile = profile_for(APP)
                profile.update(changes)
                with self.assertRaisesRegex(ValueError, "App Store distribution"):
                    validate(profile, APP, TEAM, FINGERPRINT)

        for key, value in (("get-task-allow", True), ("beta-reports-active", False)):
            with self.subTest(entitlement=key):
                profile = profile_for(APP)
                profile["Entitlements"][key] = value
                with self.assertRaisesRegex(ValueError, "App Store distribution"):
                    validate(profile, APP, TEAM, FINGERPRINT)


if __name__ == "__main__":
    unittest.main()
