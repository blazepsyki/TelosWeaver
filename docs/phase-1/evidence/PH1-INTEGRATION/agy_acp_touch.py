"""Antigravity 헤드리스 대화를 확장 대화 목록에 올립니다 (OD-44).

agy 1.6.4부터 `-p`·`--input-format stream-json` 대화는 `non_top_level`로 기록돼 확장 목록에서 빠지고,
`agy acp` 세션에서 Turn을 한 번 보내면 목록에 올라옵니다. 이 도구는 ACP로 대화를 불러와 한 Turn을 보냅니다.
대화에 Turn이 하나 붙고 대화 전체를 입력으로 읽으므로 사용량이 듭니다. 마지막 인자로 그 Turn의 모델을 바꿀 수 있습니다.

사용: python agy_acp_touch.py <agy 경로> <대화 ID> <cwd> <메시지> [모델 ID]
"""
import json, subprocess, sys, threading, queue
agy, sid, cwd, text = sys.argv[1:5]
p = subprocess.Popen([agy, "acp", "--app_data_dir=antigravity"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=cwd)
q = queue.Queue()
threading.Thread(target=lambda: [q.put(l) for l in p.stdout], daemon=True).start()
n = 0
def call(method, params, timeout=300):
    global n; n += 1; mid = n
    p.stdin.write((json.dumps({"jsonrpc": "2.0", "id": mid, "method": method, "params": params}) + "\n").encode()); p.stdin.flush()
    while True:
        msg = json.loads(q.get(timeout=timeout))
        if msg.get("id") == mid and ("result" in msg or "error" in msg):
            return msg
        if "method" in msg and "id" in msg:  # 클라이언트 요청(권한 등)은 거부
            p.stdin.write((json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": {"outcome": {"outcome": "cancelled"}}}) + "\n").encode()); p.stdin.flush()
        elif msg.get("method") == "session/update":
            u = msg["params"].get("update", {})
            if u.get("sessionUpdate") == "agent_message_chunk": print("chunk:", str(u.get("content", {}).get("text", ""))[:80])
try:
    r = call("initialize", {"protocolVersion": 1, "clientCapabilities": {"fs": {"readTextFile": False, "writeTextFile": False}, "terminal": False}})
    print("init:", json.dumps(r.get("result", r.get("error")))[:300])
    r = call("session/load", {"sessionId": sid, "cwd": cwd, "mcpServers": []})
    print("load:", json.dumps(r.get("result", r.get("error")))[:300])
    if "error" not in r and len(sys.argv) > 5:
        m = call("session/set_model", {"sessionId": sid, "modelId": sys.argv[5]})
        print("set_model:", json.dumps(m.get("result", m.get("error")))[:200])
    if "error" not in r:
        r = call("session/prompt", {"sessionId": sid, "prompt": [{"type": "text", "text": text}]})
        print("prompt:", json.dumps(r.get("result", r.get("error")))[:300])
finally:
    p.stdin.close()
    try: p.wait(timeout=30)
    except subprocess.TimeoutExpired: p.kill()
