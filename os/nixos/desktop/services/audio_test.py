"""Headphone hearing cap, run on a private PipeWire daemon with no devices: `python3 -I os/nixos/desktop/services/audio_test.py`"""
import array
import json
import math
import os
import signal
import pathlib
import subprocess
import tempfile
import time
import unittest

REPO = pathlib.Path(__file__).resolve().parents[4]
RATE = 48000
DEVICE = "WH-1000XM4"
CALIBRATION = 117
LIMIT = 85


def a_weight_db(f):
    f2 = f * f
    ra = 12194**2 * f2 * f2 / ((f2 + 20.6**2) * math.sqrt((f2 + 107.7**2) * (f2 + 737.9**2)) * (f2 + 12194**2))
    return 20 * math.log10(ra) + 2.0


def evaluate():
    expr = f"""
      let flake = builtins.getFlake "{REPO}";
          pkgs = flake.inputs.nixpkgs.legacyPackages.x86_64-linux;
      in (import {REPO}/os/nixos/desktop/services/audio.nix {{
        inherit pkgs; lib = pkgs.lib; user.sound.device_limiters."{DEVICE}" = {LIMIT};
      }}).services.pipewire"""
    return json.loads(subprocess.run(["nix", "eval", "--impure", "--json", "--expr", expr], check=True, capture_output=True, text=True).stdout)


PIPEWIRE = evaluate()
RULES = PIPEWIRE["wireplumber"]["extraConfig"]["50-headphone-safety"]["content"]["monitor.bluez.rules"]
LADSPA_PATH = ":".join(f"{p}/lib/ladspa" for p in PIPEWIRE["wireplumber"]["extraLadspaPackages"])
SINK_PROPS = next(r["actions"]["update-props"] for r in RULES if "audioconvert.filter-graph.0" in r["actions"]["update-props"])


class Daemon:
    def __enter__(self):
        self.dir = tempfile.TemporaryDirectory(dir=os.environ["XDG_RUNTIME_DIR"], prefix="pwtest")
        root = pathlib.Path(self.dir.name)
        (root / "daemon.conf").write_text(json.dumps({
            "context.properties": {"core.daemon": True, "core.name": "pwtest", "default.clock.rate": RATE},
            "context.spa-libs": {"audio.convert.*": "audioconvert/libspa-audioconvert", "support.*": "support/libspa-support"},
            "context.modules": [{"name": f"libpipewire-module-{m}"} for m in ["protocol-native", "access", "client-node", "adapter", "link-factory", "metadata", "spa-node-factory"]],
            "context.objects": [{"factory": "spa-node-factory", "args": {"factory.name": "support.node.driver", "node.name": "driver", "priority.driver": 20000}}],
        }))
        self.env = os.environ | {"PIPEWIRE_RUNTIME_DIR": str(root), "PIPEWIRE_REMOTE": "pwtest", "LADSPA_PATH": LADSPA_PATH}
        self.log = (root / "daemon.log").open("w")
        self.proc = subprocess.Popen(["pipewire", "-c", str(root / "daemon.conf")], env=self.env | {"PIPEWIRE_CONFIG_DIR": str(root)}, stdout=self.log, stderr=self.log)
        for _ in range(100):
            if (root / "pwtest").exists():
                return self
            assert self.proc.poll() is None, (root / "daemon.log").read_text()
            time.sleep(0.05)
        raise TimeoutError("private pipewire never opened its socket")

    def __exit__(self, *exc):
        self.proc.terminate()
        self.proc.wait(timeout=10)
        self.log.close()
        self.dir.cleanup()

    def run(self, *args):
        return subprocess.run(args, env=self.env, check=True, capture_output=True, text=True, timeout=20).stdout

    def node_id(self, name):
        for _ in range(100):
            ids = [o["id"] for o in json.loads(self.run("pw-dump")) if o["type"].endswith(":Node") and o["info"]["props"].get("node.name") == name]
            if ids:
                return ids[0]
            time.sleep(0.05)
        raise TimeoutError(name)

    def play(self, freq, seconds=3.0, volume=1.0, props=SINK_PROPS, during=None):
        """Full-scale stereo sine through a stream carrying the sink's props; returns what came out of it."""
        root = pathlib.Path(self.dir.name)
        tone = array.array("f", (s for n in range(int(seconds * RATE)) for s in [math.sin(2 * math.pi * freq * n / RATE)] * 2))
        (root / "in.raw").write_bytes(tone.tobytes())
        fmt = ["-a", "--format", "f32", "--rate", str(RATE), "--channels", "2", "--target", "0"]
        dsp = {"adapter.auto-port-config": {"mode": "dsp", "position": "preserve"}}  # no session manager here to configure the ports
        rec = subprocess.Popen(["pw-record", *fmt, "-P", json.dumps(dsp | {"node.name": "rec"}), str(root / "out.raw")], env=self.env)
        play = subprocess.Popen(["pw-play", *fmt, "--volume", str(volume), "-P", json.dumps(props | dsp | {"node.name": "dut"}), str(root / "in.raw")], env=self.env)
        for _ in range(100):
            ports = self.run("pw-link", "-o") + self.run("pw-link", "-i")
            if all(p in ports for p in ["dut:output_FL", "dut:output_FR", "rec:input_FL", "rec:input_FR"]):
                break
            assert play.poll() is None and rec.poll() is None
            time.sleep(0.05)
        for side in ["FL", "FR"]:
            self.run("pw-link", f"dut:output_{side}", f"rec:input_{side}")
        if during:
            during(self)
        play.wait(timeout=seconds + 10)
        rec.send_signal(signal.SIGINT)
        rec.wait(timeout=10)
        out = array.array("f")
        out.frombytes((root / "out.raw").read_bytes())
        return out[0::2]


def rms_db(x):
    return 10 * math.log10(max(sum(v * v for v in x) / len(x), 1e-30))


def steady(x):
    """Last second: the cap's RMS detector has settled by then."""
    assert len(x) > 1.5 * RATE, len(x)
    return x[-RATE:]


class HearingCap(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.daemon = Daemon().__enter__()

    @classmethod
    def tearDownClass(cls):
        cls.daemon.__exit__(None, None, None)

    def test_single_point_of_control(self):
        self.assertNotIn("50-headphone-safety", PIPEWIRE["extraConfig"]["pipewire"])  # no separate filter sink/stream pair to keep in sync

    def test_cap_follows_a_weighting(self):
        ceiling = LIMIT - CALIBRATION - 3  # RMS dBFS the cap allows at 0 dB A-weight
        props = SINK_PROPS | {"channelmix.max-volume": 1.0}
        for freq in [40, 100, 250, 1000, 4000]:
            with self.subTest(freq=freq):
                out = rms_db(steady(self.daemon.play(freq, props=props)))
                expected = min(-3.0, ceiling - a_weight_db(freq))
                self.assertAlmostEqual(out, expected, delta=1.5, msg=f"{freq} Hz: {out:.1f} dBFS, A-weighted cap allows {expected:.1f}")
        low, mid = (rms_db(steady(self.daemon.play(f, props=props))) for f in [40, 1000])
        self.assertGreater(low - mid, 25)

    def test_volume_scales_below_the_cap(self):
        props = SINK_PROPS | {"channelmix.max-volume": 1.0}
        full, half = (rms_db(steady(self.daemon.play(1000, volume=v, props=props))) for v in [1.0, 0.5])
        self.assertAlmostEqual(half - full, 20 * math.log10(0.5), delta=1.0)

    def test_silent_until_opened(self):
        def open_after_a_second(daemon):
            time.sleep(1.2)
            daemon.run("pw-cli", "set-param", str(daemon.node_id("dut")), "Props", '{ params = [ "channelmix.max-volume" 1.0 ] }')
        out = self.daemon.play(1000, seconds=4.0, during=open_after_a_second)
        self.assertLess(max(map(abs, out[: RATE // 2])), 1e-6)
        self.assertGreater(rms_db(out[-RATE:]), LIMIT - CALIBRATION - 3 - 1.5)

    def test_props_expose_the_cap(self):
        def check(daemon):
            node = next(o for o in json.loads(daemon.run("pw-dump")) if o["id"] == daemon.node_id("dut"))
            keys = [k for p in node["info"]["params"]["Props"] for k in p.get("params", [])[0::2]]
            self.assertIn("cap:Attack threshold (G)", keys)
            self.assertIn("channelmix.max-volume", keys)
        self.daemon.play(1000, seconds=1.5, during=check)


if __name__ == "__main__":
    unittest.main()
