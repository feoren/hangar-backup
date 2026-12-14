---
kind: measurement
measured: 2026-12-14
---

# Times of a file written through a memory mapping

Command: `python measure.py <empty folder>`

## Windows 11, NTFS

```
Windows-11-10.0.26300-SP0 Python 3.14.4
second write 5 s after the first: first write noted False, second write noted 45 s after closing False
second write 70 s after the first: first write noted False, second write noted 45 s after closing False
```

## Linux in WSL 2, ext4

```
Linux-6.18.58.1-microsoft-standard-WSL2-x86_64-with-glibc2.43 Python 3.14.4
second write 5 s after the first: first write noted True, second write noted 45 s after closing False
second write 70 s after the first: first write noted True, second write noted 45 s after closing True
```

## measure.py

```python
"""Does a write through a memory mapping change the times of a file? argv: an empty folder."""
import mmap, os, platform, sys, time

path = os.path.join(sys.argv[1], "measure.bin")

def times():
    if os.name != "nt":
        s = os.stat(path)
        return s.st_mtime_ns, s.st_ctime_ns
    import ctypes
    from ctypes import wintypes as w
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    k.CreateFileW.restype = w.HANDLE
    h = w.HANDLE(k.CreateFileW(path, 0x80, 7, None, 3, 0x02200000, None))
    info = (ctypes.c_int64 * 5)()  # FILE_BASIC_INFO: 2 LastWriteTime, 3 ChangeTime
    assert k.GetFileInformationByHandleEx(h, 0, ctypes.byref(info), 40)
    k.CloseHandle(h)
    return info[2], info[3]

print(platform.platform(), "Python", platform.python_version())
for wait in (5, 70):
    with open(path, "wb") as f:
        f.write(b"A" * 8192)
    time.sleep(5)
    start = times()
    f = open(path, "r+b")
    m = mmap.mmap(f.fileno(), 0)
    m[0:5] = b"first"
    time.sleep(wait)
    first = times()
    m[100:106] = b"second"
    time.sleep(1)
    m.close()
    f.close()
    time.sleep(45)
    last = times()
    print(f"second write {wait} s after the first: first write noted {first != start}, "
          f"second write noted 45 s after closing {last != first}", flush=True)
os.remove(path)
```
