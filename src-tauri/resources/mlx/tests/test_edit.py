"""Exercise the image sidecar with real PNGs and no inference weights."""
import base64
import io
import os
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from test_cancel import _load_server

try:
    from PIL import Image
except ImportError:
    Image = None


@unittest.skipUnless(Image, "Use the image engine's Python for the Pillow integration tests")
class EditTest(unittest.TestCase):
    def setUp(self):
        self.server = _load_server()
        self.server._ensure_pipe = Mock(return_value=Mock())

    def request(self, size, **kwargs):
        buf = io.BytesIO()
        Image.new("RGB", size, "green").save(buf, "PNG")
        return self.server.GenerateRequest(
            prompt="a field", image_base64=base64.b64encode(buf.getvalue()).decode(), **kwargs
        )

    def test_source_dimensions_and_explicit_override(self):
        for size, kwargs, expected in [
            ((832, 1248), {}, (832, 1248)),
            ((1344, 768), {"width": 0, "height": 0}, (1344, 768)),
            ((832, 1248), {"width": 512}, (832, 1248)),
            ((3000, 1500), {}, (2048, 1024)),
            ((832, 1248), {"width": 1024, "height": 1024}, (1024, 1024)),
        ]:
            with self.subTest(size=size, options=kwargs):
                self.assertEqual(self.server._edit_image(self.request(size, **kwargs)).size, expected)

    def test_edit_forwards_strength_and_reports_actual_output(self):
        def run(image, strength, **kwargs):
            self.assertEqual(image.size, (832, 1248))
            self.assertEqual(strength, 0.6)
            self.assertNotIn("width", kwargs)
            self.assertNotIn("height", kwargs)
            return SimpleNamespace(images=[Image.new("RGB", (416, 624))])

        auto = SimpleNamespace(from_pipe=lambda pipe: run)
        with patch.dict(sys.modules, diffusers=SimpleNamespace(AutoPipelineForImage2Image=auto)):
            result = self.server.generate(self.request((832, 1248), strength=0.6))
        self.assertEqual((result["width"], result["height"]), (416, 624))
        with Image.open(io.BytesIO(base64.b64decode(result["image_base64"]))) as output:
            self.assertEqual(output.size, (416, 624))


class AdapterTest(unittest.TestCase):
    def test_local_only_stack_is_unloaded_even_after_failure(self):
        server = _load_server()
        pipe = Mock()
        loader = Mock(return_value={"layer": 1})
        with tempfile.TemporaryDirectory() as root, patch.dict(os.environ, LU_MLX_LORAS=root), patch.dict(
            sys.modules, {"safetensors.torch": SimpleNamespace(load_file=loader)}
        ):
            path = Path(root) / "nested/style.safetensors"
            path.parent.mkdir()
            path.touch()
            stack = [server.Adapter(name="nested/style.safetensors", strength=0.35)]
            with self.assertRaisesRegex(RuntimeError, "cancel"):
                with server._adapters(pipe, stack):
                    raise RuntimeError("cancel")
            pipe.set_adapters.assert_called_once_with(["lu_0"], adapter_weights=[0.35])
            pipe.unload_lora_weights.assert_called_once()
            with self.assertRaises((ValueError, FileNotFoundError)):
                with server._adapters(pipe, [server.Adapter(name="../other.safetensors")]):
                    self.fail("unexpected path accepted")
            loader.assert_called_once()
