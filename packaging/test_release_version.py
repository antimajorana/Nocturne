import unittest
from release_version import choose


class ReleaseVersionTest(unittest.TestCase):
    def test_patch_and_explicit_milestone(self):
        self.assertEqual(choose("0.0.28", "0.1.0"), "0.1.0")
        self.assertEqual(choose("0.1.0", ""), "0.1.1")
        self.assertEqual(choose("0.1.9"), "0.1.10")

    def test_no_downgrades_invalid_tags_or_platform_collisions(self):
        for version in ["v0.1.0", "0.00.30", "0.0.28", "0.0.2", "0.0.31\n", "0.0.30-rc1",
                        "1.0.0\nrelease=true", "1.256.0", "0.0.1000", "999.0.0"]:
            with self.subTest(version=version), self.assertRaises(ValueError):
                choose("0.0.28", version)
