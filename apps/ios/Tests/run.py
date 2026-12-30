"""Run from apps/ios. The mock's first stdout line goes directly to the test."""
import pathlib
import sys
import subprocess

root = pathlib.Path(__file__).resolve().parents[3]
ios = root / "apps/ios"
binary = "/tmp/chorus-ios-dd/LogicTests"
pathlib.Path(binary).parent.mkdir(exist_ok=True)
subprocess.run(["swiftc", *sys.argv[1:], "-swift-version", "6", *sorted((ios / "Chorus/Core").glob("*.swift")),
                ios / "Chorus/Connection.swift", ios / "Tests/LogicTests.swift", "-o", binary], check=True)
with subprocess.Popen(["python3", "apps/mobile-mock/server.py", "47901"], cwd=root,
                      stdout=subprocess.PIPE) as mock:
    try:
        link = mock.stdout.readline()
        # The mock prints just before binding. Never run against an existing service.
        try:
            mock.wait(timeout=0.4)
            raise RuntimeError("Mock failed to start")
        except subprocess.TimeoutExpired:
            subprocess.run([binary], input=link, check=True, timeout=35)
    finally:
        mock.terminate()
