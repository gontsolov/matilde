#!/usr/bin/env python3
"""Create bundle metadata for the Matilde Beta app without interpolating unescaped XML in shell."""
import json
import os
import plistlib
import re
import sys
from pathlib import Path

config = json.loads(Path("Config/release.json").read_text())
version = os.environ.get("RUNE_VERSION", config["version"])
if not re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", version):
    raise SystemExit("RUNE_VERSION must be a stable version such as 0.1.0")
info = {
    "CFBundleDevelopmentRegion": "en",
    "CFBundleExecutable": config["executable"],
    "CFBundleIdentifier": config["bundleIdentifier"],
    "CFBundleInfoDictionaryVersion": "6.0",
    "CFBundleName": config["displayName"],
    "CFBundleDisplayName": config["displayName"],
    "CFBundleIconFile": "Matilde.icns",
    "CFBundlePackageType": "APPL",
    "CFBundleShortVersionString": version,
    "CFBundleVersion": version,
    "LSMinimumSystemVersion": "14.0",
    "NSHighResolutionCapable": True,
    "NSSupportsAutomaticGraphicsSwitching": True,
    # Sparkle: the beta's own feed, the same EdDSA public key as Matilde, manual checks offered
    # and automatic checks on by default; never automatic installation or profile submission.
    "SUFeedURL": config["feedURL"],
    "SUPublicEDKey": config["sparklePublicKey"],
    "SUVerifyUpdateBeforeExtraction": True,
    "SURequireSignedFeed": True,
    "SUEnableAutomaticChecks": True,
    "SUAutomaticallyUpdate": False,
    "SUAllowsAutomaticUpdates": False,
    "SUSendProfileInfo": False,
}
with Path(sys.argv[1]).open("wb") as file:
    plistlib.dump(info, file)
