import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from PIL import Image, ImageChops, ImageDraw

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
                 footer="A readable caption.", duration=4000, focus=[30, 30, 300, 80], arrow="below", tray=i == 7)
            for i in range(9)
        ]
        self.scenes.append(dict(
            card=dict(title="Waiting in the tray", figures=[["0.7 MiB", "memory"], ["0 ms", "CPU time"], ["0", "disk reads or writes"]]),
            heading="Scene 10", caption="Measured numbers.", footer="A readable caption.", duration=4000, tray=False))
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
            # Four frames for each screenshot as its arrow moves in, one for the card.
            self.assertEqual(gif.n_frames, 37)
            self.assertEqual(gif.info["loop"], 0)
            duration = 0
            for index in range(gif.n_frames):
                gif.seek(index)
                duration += gif.info["duration"]
            self.assertEqual(duration, 40_000)

    def test_a_card_shows_its_figures_and_the_enlarged_tray_icon_without_an_arrow(self):
        def card_frame(value):
            self.scenes[9]["card"]["figures"][0][0] = value
            self.write_scenes()
            output = self.root / f"{value}.gif"
            encode(self.manifest, output)
            with Image.open(output) as gif:
                gif.seek(36)
                self.assertEqual(gif.info["duration"], 4000, "the card is one frame for its whole scene")
                return gif.convert("RGB")

        frame = card_frame("0.7 MiB")
        body = frame.crop((0, 108, 960, 708))
        orange = [rgb for rgb in body.getdata() if max(abs(a - b) for a, b in zip(rgb, (0xFF, 0xBD, 0x59))) <= 24]
        self.assertEqual(orange, [], "a card has no arrow")
        green = [rgb for rgb in body.getdata() if rgb[1] - max(rgb[0], rgb[2]) > 40]
        self.assertGreater(len(green), 2000, "the tray icon is shown well above its 24-pixel footer size")
        footer = frame.crop((0, 712, 960, 748))
        self.assertFalse(any(g - max(r, b) > 40 for r, g, b in footer.getdata()), "the card's footer has no tray icon")
        # Every frame shares one palette, so a new figure shifts some colours slightly everywhere; only count real changes.
        changed = Image.eval(ImageChops.difference(frame, card_frame("9.9 MiB")), lambda v: 255 if v > 64 else 0).getbbox()
        self.assertIsNotNone(changed, "the figures come from the manifest")
        self.assertTrue(108 <= changed[1] and changed[3] <= 708, f"only the card's body changes: {changed}")

    def test_refuses_a_figure_too_wide_for_the_card(self):
        self.scenes[9]["card"]["figures"][1][1] = "a label far too long to sit under its figure in the card"
        self.write_scenes()
        with self.assertRaisesRegex(ValueError, "too wide"):
            encode(self.manifest, self.root / "demo.gif")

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
            gif.seek(28)
            tray = greenest(gif.convert("RGB"), (24, 718, 48, 742))
        self.assertLessEqual(max(abs(a - b) for a, b in zip(mark, (16, 124, 16))), 16, mark)
        self.assertGreater(tray, 40)


if __name__ == "__main__":
    unittest.main()
