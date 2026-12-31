"""Write codesign entitlements for an explicit app or WidgetKit profile."""

import plistlib
import sys

profile_path, bundle_id, output_path = sys.argv[1:]
with open(profile_path, "rb") as source:
    profile = plistlib.load(source)
allowed = profile["Entitlements"]
team = allowed["com.apple.developer.team-identifier"]
app_id = allowed["application-identifier"]
if app_id.partition(".")[2] != bundle_id:
    sys.exit(f"A provisioning profile for the explicit bundle ID {bundle_id} is required.")

entitlements = {
    "application-identifier": app_id,
    "com.apple.developer.team-identifier": team,
    "get-task-allow": allowed.get("get-task-allow", False),
}
if allowed.get("beta-reports-active") is True:
    entitlements["beta-reports-active"] = True

with open(output_path, "wb") as destination:
    plistlib.dump(entitlements, destination)
print(team)
