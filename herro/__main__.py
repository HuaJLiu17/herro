import sys

# Compatible launcher and native profile ownership shared with Rust. This module
# opens no settings, database, microphone or model before selecting the route.
import ctypes
from ctypes import wintypes
import hashlib
import os
from pathlib import Path
import subprocess


def instance_name(profile: Path) -> str:
    """Match supervisor.rs without randomized Python/Rust hashes."""
    path = str(Path(profile).resolve(strict=False)).replace("/", "\\")
    if path.startswith("\\\\?\\UNC\\"):
        path = "\\\\" + path[8:]
    elif path.startswith("\\\\?\\"):
        path = path[4:]
    path = path.translate(str.maketrans("ABCDEFGHIJKLMNOPQRSTUVWXYZ", "abcdefghijklmnopqrstuvwxyz"))
    path = path.rstrip("\\")
    return "Local\\Herro.Profile." + hashlib.sha256(path.encode("utf-8")).hexdigest()


class _InstanceGuard:
    """Own exactly one close of each non-inherited kernel handle."""

    def __init__(self, kernel32, mutex, show_event):
        self._kernel32 = kernel32
        self._mutex = mutex
        self._show_event = show_event

    def take_show_request(self) -> bool:
        return bool(self._show_event and self._kernel32.WaitForSingleObject(self._show_event, 0) == 0)

    def close(self) -> None:
        for name in ("_mutex", "_show_event"):
            handle = getattr(self, name, None)
            if handle:
                self._kernel32.CloseHandle(handle)
                setattr(self, name, None)

    def __del__(self):
        self.close()


def acquire_instance(profile: Path) -> _InstanceGuard | None:
    """Return None for an existing owner, signaling its shared show event."""
    if os.name != "nt":
        raise RuntimeError("Herro instance ownership requires Windows")
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.CreateEventW.argtypes = [ctypes.c_void_p, wintypes.BOOL, wintypes.BOOL, wintypes.LPCWSTR]
    kernel32.CreateEventW.restype = wintypes.HANDLE
    kernel32.CreateMutexW.argtypes = [ctypes.c_void_p, wintypes.BOOL, wintypes.LPCWSTR]
    kernel32.CreateMutexW.restype = wintypes.HANDLE
    kernel32.SetEvent.argtypes = [wintypes.HANDLE]
    kernel32.SetEvent.restype = wintypes.BOOL
    kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
    kernel32.CloseHandle.restype = wintypes.BOOL
    kernel32.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
    kernel32.WaitForSingleObject.restype = wintypes.DWORD
    name = instance_name(profile)
    event = kernel32.CreateEventW(None, False, False, name + ".show")
    if not event:
        raise ctypes.WinError(ctypes.get_last_error())
    mutex = kernel32.CreateMutexW(None, False, name)
    error = ctypes.get_last_error()
    if not mutex:
        kernel32.CloseHandle(event)
        raise ctypes.WinError(error)
    guard = _InstanceGuard(kernel32, mutex, event)
    if error == 183:  # ERROR_ALREADY_EXISTS; object lifetime is the instance gate.
        try:
            if not kernel32.SetEvent(event):
                raise ctypes.WinError(ctypes.get_last_error())
            return None
        finally:
            guard.close()
    return guard


def main(argv=None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    legacy = os.environ.get("HERRO_LEGACY") == "1" or "--legacy" in args
    args = [argument for argument in args if argument != "--legacy"]
    # Resolve an explicit profile before changing the native child's cwd, and
    # pass it through the environment before the legacy config module imports.
    native_args, legacy_args, selected_profile = [], [], None
    index = 0
    while index < len(args):
        argument = args[index]
        if argument == "--profile" or argument.startswith("--profile="):
            if selected_profile is not None:
                raise ValueError("Specify --profile only once")
            if argument == "--profile":
                index += 1
                if index >= len(args) or not args[index]:
                    raise ValueError("--profile requires a directory")
                value = args[index]
            else:
                value = argument.partition("=")[2]
                if not value:
                    raise ValueError("--profile requires a directory")
            selected_profile = str(Path(value).resolve(strict=False))
            native_args.extend(["--profile", selected_profile])
        else:
            native_args.append(argument)
            legacy_args.append(argument)
        index += 1
    project = Path(__file__).resolve().parent.parent
    executable = project / "target" / "release" / "herro.exe"
    if not legacy and executable.is_file():
        # Rust owns the process tree after this short-lived launcher exits.
        # No shell is involved; spaces remain inside their original argument.
        subprocess.Popen(
            [str(executable), "--project-root", str(project), *native_args],
            cwd=str(project), close_fds=True,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        )
        return 0
    if legacy:
        os.environ["HERRO_LEGACY"] = "1"
    if selected_profile is not None:
        os.environ["HERRO_PROFILE"] = selected_profile
    # Native launches must never instantiate the retained controller's adapters.
    from .app import main as legacy_main
    sys.argv = [sys.argv[0], *legacy_args]
    return legacy_main()


if __name__ == "__main__":
    sys.exit(main())
