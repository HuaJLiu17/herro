"""Read-only survey: text-field candidates per visible window (no clicks, no typing, no titles)."""
import ctypes, sys, time
from ctypes import wintypes
sys.coinit_flags = 0
import comtypes, comtypes.client
comtypes.client.GetModule("UIAutomationCore.dll")
from comtypes.gen import UIAutomationClient as U
uia = comtypes.CoCreateInstance(U.CUIAutomation8._reg_clsid_, interface=U.IUIAutomation2, clsctx=comtypes.CLSCTX_INPROC_SERVER)
uia.ConnectionTimeout = 1500; uia.TransactionTimeout = 1500
user32 = ctypes.windll.user32
def proc_name(hwnd):
    pid = wintypes.DWORD(); user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    h = ctypes.windll.kernel32.OpenProcess(0x1000, False, pid.value)
    buf = ctypes.create_unicode_buffer(512); n = wintypes.DWORD(512)
    ctypes.windll.kernel32.QueryFullProcessImageNameW(h, 0, buf, ctypes.byref(n)); ctypes.windll.kernel32.CloseHandle(h)
    return buf.value.rsplit("\\", 1)[-1]
wins = []
@ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
def cb(h, _):
    if user32.IsWindowVisible(h) and not user32.IsIconic(h) and user32.GetWindowTextLengthW(h) > 0:
        wins.append(h)
    return True
user32.EnumWindows(cb, 0)
cond = uia.CreateAndConditionFromArray([
    uia.CreateOrCondition(uia.CreatePropertyCondition(U.UIA_ControlTypePropertyId, U.UIA_EditControlTypeId),
                          uia.CreatePropertyCondition(U.UIA_ControlTypePropertyId, U.UIA_DocumentControlTypeId)),
    uia.CreatePropertyCondition(U.UIA_IsOffscreenPropertyId, False),
    uia.CreatePropertyCondition(U.UIA_IsEnabledPropertyId, True),
])
cache = uia.CreateCacheRequest()
for p in (U.UIA_ControlTypePropertyId, U.UIA_BoundingRectanglePropertyId, U.UIA_IsKeyboardFocusablePropertyId,
          U.UIA_IsValuePatternAvailablePropertyId, U.UIA_ValueIsReadOnlyPropertyId, U.UIA_IsTextPatternAvailablePropertyId,
          U.UIA_FrameworkIdPropertyId):
    cache.AddProperty(p)
for h in wins[:25]:
    t = time.perf_counter()
    try:
        root = uia.ElementFromHandle(h)
        found = root.FindAllBuildCache(U.TreeScope_Descendants, cond, cache)
        rows = []
        for i in range(found.Length):
            e = found.GetElement(i)
            g = e.GetCachedPropertyValue
            ct = "Edit" if g(U.UIA_ControlTypePropertyId) == U.UIA_EditControlTypeId else "Doc"
            hasv = g(U.UIA_IsValuePatternAvailablePropertyId)
            r = g(U.UIA_BoundingRectanglePropertyId)
            rows.append(f"{ct}(foc={int(g(U.UIA_IsKeyboardFocusablePropertyId))},val={int(hasv)},ro={int(g(U.UIA_ValueIsReadOnlyPropertyId)) if hasv else '-'},txt={int(g(U.UIA_IsTextPatternAvailablePropertyId))},{g(U.UIA_FrameworkIdPropertyId)},{int(r[2])}x{int(r[3])})")
        print(f"{proc_name(h):28} {1000*(time.perf_counter()-t):6.0f} ms  {len(rows), rows[:8]}")
    except Exception as ex:
        print(f"{proc_name(h):28} error {type(ex).__name__}: {ex}")
