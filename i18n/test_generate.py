"""Offline checks for combining independent groups of translated labels."""
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import generate


class LocalGroups(unittest.TestCase):
    def setUp(self):
        self.spec = generate.read(generate.SOURCE.read_bytes())
        self.catalog = generate.read(generate.CATALOG.read_bytes())
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.path = Path(root.name)
        (self.path / "luge.json").write_bytes((generate.HERE / "luge.json").read_bytes())
        location = patch.object(generate, "HERE", self.path)
        location.start()
        self.addCleanup(location.stop)

    def group(self, name, key):
        data = {tag: {key: tag} for tag in self.catalog}
        (self.path / f"luge-{name}.json").write_text(generate.dump(data), encoding="utf-8")

    def test_order_and_conflicts(self):
        self.group("player", "luge.playerTest")
        self.group("browse", "luge.browseTest")
        spec, labels = generate.combine(self.spec, self.catalog)
        self.assertEqual(spec["keys"][-2:], ["luge.browseTest", "luge.playerTest"])
        self.assertIn("PlayerTest", generate.render(spec, labels))
        self.group("other", "luge.playerTest")
        with self.assertRaisesRegex(ValueError, "conflicting sources"):
            generate.combine(self.spec, self.catalog)

    def test_missing_language(self):
        (self.path / "luge-new.json").write_text('{"en": {"luge.test": "Test"}}')
        with self.assertRaisesRegex(ValueError, "languages"):
            generate.combine(self.spec, self.catalog)


if __name__ == "__main__":
    unittest.main()
