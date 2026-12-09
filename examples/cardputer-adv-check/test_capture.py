# SPDX-License-Identifier: MIT
import unittest

from capture import check_snapshot, imu_axis_up


class CardputerSnapshotTests(unittest.TestCase):
    def snapshot(self, bmi="69", pullup="00,00,00", accel="0.02,-0.03,0.98"):
        return [
            "ADV target adv=1 flash=8388608 psram=0",
            "ADV display width=240 height=135",
            "ADV codec addr=18 ack=1 id=8311",
            "ADV codec-burst addr=18 ack=1 data=83ff",
            "ADV tca phase=boot low_ok=1",
            f"ADV tca phase=ready low_ok=1 pullup_ok=1 regs2c={pullup} irq=1",
            f"ADV bmi addr={bmi} ack=1 id=24",
            f"ADV imu enabled=1 raw_ok=1 accel={accel}",
            "ADV snapshot-end",
        ]

    def test_passes_a_face_up_board_with_small_sensor_error(self):
        self.assertTrue(all(check_snapshot(self.snapshot()).values()))

    def test_rejects_the_wrong_bmi270_address(self):
        self.assertFalse(check_snapshot(self.snapshot(bmi="68"))["imu_at_rest"])

    def test_rejects_unexpected_keypad_pullup_registers(self):
        self.assertFalse(check_snapshot(self.snapshot(pullup="ff,ff,ff"))["keypad_initialized"])

    def test_requires_positive_vertical_gravity(self):
        for accel in ("1,0,0", "0,0,-1", "0,0,0.5", "0,0,1.5", "bad", "0,1"):
            with self.subTest(accel=accel):
                self.assertFalse(check_snapshot(self.snapshot(accel=accel))["imu_at_rest"])

    def test_edge_poses_require_the_expected_axis_and_sign(self):
        for axis, positive, negative, wrong_axis in [
            (0, "1.01,-0.02,0.03", "-1.01,-0.02,0.03", "0.01,0.99,0.02"),
            (1, "0.02,0.98,-0.06", "0.02,-0.98,-0.06", "1.01,0.02,-0.06"),
        ]:
            imu = {"enabled": "1", "raw_ok": "1"}
            with self.subTest(axis=axis):
                self.assertTrue(imu_axis_up(dict(imu, accel=positive), axis))
                self.assertFalse(imu_axis_up(dict(imu, accel=negative), axis))
                self.assertFalse(imu_axis_up(dict(imu, accel=wrong_axis), axis))


if __name__ == "__main__":
    unittest.main()
