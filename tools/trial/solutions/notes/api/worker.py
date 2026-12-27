import time

print("notes worker started", flush=True)
tick = 0
while True:
    time.sleep(5)
    tick += 1
    print(f"notes worker alive, tick {tick}", flush=True)
