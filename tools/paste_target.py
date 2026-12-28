"""붙여넣기 점검용 가짜 터미널: ssh 처럼 콘솔을 가상 터미널 입력으로 두고, 들어온 바이트를 그대로 적습니다."""
import ctypes
import os
import sys
import threading

title, log = sys.argv[1], sys.argv[2]
k = ctypes.windll.kernel32
k.GetStdHandle.restype = ctypes.c_void_p
k.SetConsoleMode(ctypes.c_void_p(k.GetStdHandle(-10)), 0x0200)  # ENABLE_VIRTUAL_TERMINAL_INPUT 만
k.SetConsoleTitleW(title)
threading.Timer(60, lambda: os._exit(0)).start()
while True:
    data = os.read(0, 1024)
    # 점검 스크립트가 읽을 수 있게 매번 닫습니다.
    with open(log, "ab") as f:
        f.write(data)
