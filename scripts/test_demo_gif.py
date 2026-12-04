import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from PIL import Image, ImageDraw

from demo_gif import encode


class DemoGifTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="tss-demo-encoder-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        image = Image.new("RGB", (640, 480), "white")
        ImageDraw.Draw(image).text((40, 40), "A disposable app window", fill="black")
        image.save(self.root / "shot.png")
        self.scenes = [
            dict(shot="shot.png", heading=f"Scene {i + 1}", caption="Only demo data.",
                 footer="A readable caption.", duration=4000, focus=[30, 30, 300, 80], arrow="below", tray=i == 6)
            for i in range(7)
        ]
        self.manifest = self.root / "story.json"
        self.manifest.write_text(json.dumps(self.scenes), encoding="utf-8")

    def write_scenes(self):
        self.manifest.write_text(json.dumps(self.scenes), encoding="utf-8")

    def test_decoded_contract_and_identical_bytes_on_repeat(self):
        first, second = self.root / "first.gif", self.root / "second.gif"
        encode(self.manifest, first)
        encode(self.manifest, second)
        self.assertEqual(hashlib.sha256(first.read_bytes()).digest(), hashlib.sha256(second.read_bytes()).digest())
        self.assertLess(first.stat().st_size, 5_000_000)
        with Image.open(first) as gif:
            self.assertEqual(gif.size, (960, 760))
            self.assertEqual(gif.n_frames, 28)
            self.assertEqual(gif.info["loop"], 0)
            duration = 0
            for index in range(gif.n_frames):
                gif.seek(index)
                duration += gif.info["duration"]
            self.assertEqual(duration, 28_000)

    def test_an_arrow_points_at_the_focus_and_no_box_is_drawn(self):
        # The 640x480 shot is pasted unscaled at (160, 168). The arrow comes from the left of the focus and moves in
        # towards it over the scene's first frames.
        self.scenes[0].update(focus=[200, 200, 300, 240], arrow="left")
        self.write_scenes()
        output = self.root / "demo.gif"
        encode(self.manifest, output)

        def orange(rgb):
            return max(abs(a - b) for a, b in zip(rgb, (0xFF, 0xBD, 0x59))) <= 24

        with Image.open(output) as gif:
            reach = []
            for index in (0, 3):
                gif.seek(index)
                frame = gif.convert("RGB")
                row = [x for x in range(960) if orange(frame.getpixel((x, 168 + 220)))]
                reach.append(max(row, default=-1))
                outline = [frame.getpixel((x, 168 + 200)) for x in range(160 + 200, 160 + 300)]
                outline += [frame.getpixel((160 + 300, y)) for y in range(168 + 200, 168 + 240)]
                self.assertFalse(any(orange(rgb) for rgb in outline), "the focus has no box around it")
        first, settled = reach
        self.assertTrue(160 + 200 - 24 <= settled < 160 + 200, f"the settled arrow ends just left of the focus: {settled}")
        self.assertGreaterEqual(settled - first, 12, "the arrow moves in towards the focus")

    def test_refuses_an_arrow_over_the_captions(self):
        Image.new("RGB", (936, 600), "white").save(self.root / "shot.png")
        self.scenes[0].update(focus=[100, 0, 200, 20], arrow="above")
        self.write_scenes()
        with self.assertRaisesRegex(ValueError, "arrow"):
            encode(self.manifest, self.root / "demo.gif")

    def test_rejected_encoding_preserves_previous_output(self):
        output = self.root / "demo.gif"
        output.write_bytes(b"previous approved GIF")
        with patch("demo_gif.MAX_BYTES", 1), self.assertRaisesRegex(ValueError, "strictly smaller"):
            encode(self.manifest, output)
        self.assertEqual(output.read_bytes(), b"previous approved GIF")
        self.assertFalse(output.with_suffix(".tmp").exists())

    def test_refuses_a_capture_outside_its_folder(self):
        self.scenes[0]["shot"] = "..\\unrelated.png"
        self.write_scenes()
        with self.assertRaisesRegex(ValueError, "beside the manifest"):
            encode(self.manifest, self.root / "demo.gif")

    def test_small_green_status_colours_survive_the_shared_palette(self):
        # Thousands of large shades crowd the palette, as the window's banner does. A small green mark in the window
        # and the green tray icon must still come out green, not merged into a grey.
        image = Image.new("RGB", (640, 480))
        image.putdata([(40 + y * 200 // 480,) * 2 + (40 + x * 215 // 640,) for y in range(480) for x in range(640)])
        ImageDraw.Draw(image).rectangle((500, 400, 515, 415), fill=(16, 124, 16))
        image.save(self.root / "shot.png")
        output = self.root / "demo.gif"
        encode(self.manifest, output)

        def greenest(frame, box):
            return max(g - max(r, b) for r, g, b in frame.crop(box).getdata())

        with Image.open(output) as gif:
            gif.seek(0)
            mark = gif.convert("RGB").getpixel((160 + 508, 168 + 408))
            gif.seek(24)
            tray = greenest(gif.convert("RGB"), (24, 718, 48, 742))
        self.assertLessEqual(max(abs(a - b) for a, b in zip(mark, (16, 124, 16))), 16, mark)
        self.assertGreater(tray, 40)


if __name__ == "__main__":
    unittest.main()
