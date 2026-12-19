"""Linux smoke test. All business I/O goes through MCP or the authenticated API.
No database paths are read, and no inherited address or credential is used."""
import contextlib, json, os, pathlib, secrets, select, socket, ssl, subprocess, sys, tempfile, time
import urllib.error, urllib.request, uuid
from http.client import HTTPSConnection
from datetime import datetime, timezone, timedelta

class Client:
    def __init__(self, command):
        self.p = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.n = 0
        self.rpc("initialize", {"protocolVersion":"2025-06-18","capabilities":{},
                                "clientInfo":{"name":"sync-acceptance","version":"1"}})
        self.rpc("notifications/initialized", {}, notify=True)

    def rpc(self, method, params, notify=False, fail=False):
        self.n += 1
        req = dict(jsonrpc="2.0", method=method, params=params)
        if not notify:
            req["id"] = self.n
        self.p.stdin.write(json.dumps(req, ensure_ascii=False).encode()+b"\n")
        self.p.stdin.flush()
        if notify:
            return
        assert select.select([self.p.stdout],[],[],10)[0], "no reply to "+method
        reply=json.loads(self.p.stdout.readline())
        assert reply["id"] == self.n
        error = "error" in reply or reply.get("result",{}).get("isError",False)
        assert error == fail, (method,reply.get("error"),reply.get("result",{}).get("content",[])[:1])
        return reply.get("result", {})

    def call(self, tool, fail=False, **args):
        res=self.rpc("tools/call",dict(name=tool,arguments=args),fail=fail)
        if not fail:
            return res["structuredContent"]

    def close(self):
        self.p.stdin.close()
        try:
            self.p.wait(timeout=4)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()

def exercise(root, binary):
    host="127.0.0.1"
    with socket.socket() as temp:
        temp.bind((host,0))
        addr=host+":"+str(temp.getsockname()[1])
    env=os.environ.copy()
    env.update(WORKBENCH_DB=str(root/"local.db"),WORKBENCH_BIND=addr,WORKBENCH_SOCKET=str(root/"sync.sock"),
        WORKBENCH_CERT=str(root/"cert.pem"),WORKBENCH_KEY=str(root/"key.pem"),WORKBENCH_BACKUPS=str(root/"backups"),
        WORKBENCH_RULES=str(root/"approved.md"),TZ="UTC")
    (root/"approved.md").write_text("测试规范",encoding="utf-8")
    subprocess.run(["openssl","req","-newkey","rsa:2048","-nodes","-x509","-days","1",
        "-subj","/CN=localhost","-addext","subjectAltName=IP:"+host,
        "-keyout",env["WORKBENCH_KEY"],"-out",env["WORKBENCH_CERT"]],check=True,stderr=subprocess.DEVNULL)
    def admin(*args):
        return subprocess.check_output([binary,*args],env=env,text=True).strip()
    def start():
        p=subprocess.Popen([binary,"serve"],env=env)
        for _ in range(100):
            assert p.poll() is None, "service failed to start"
            with socket.socket() as s:
                if s.connect_ex((host,int(addr.split(":")[1]))) == 0 and (root/"sync.sock").exists():
                    return p
            time.sleep(.05)
        p.terminate()
        raise TimeoutError("start")
    token=secrets.token_hex(32)
    did=str(uuid.uuid4())
    bind={"version":1,"device":did}
    def http(route, data=None, auth=token, expected=200, **fields):
        payload={**bind,"data":data,**fields}
        req=urllib.request.Request("https://"+addr+"/v1/"+route,data=json.dumps(payload).encode(),
            headers={"Authorization":"Bearer "+auth,"Content-Type":"application/json"})
        ctx=ssl.create_default_context(cafile=env["WORKBENCH_CERT"])
        try:
            resp=urllib.request.urlopen(req,context=ctx,timeout=15)
        except urllib.error.HTTPError as exc:
            resp=exc
        assert resp.status==expected,(route,resp.status,resp.read()[:120])
        return json.load(resp)
    @contextlib.contextmanager
    def connect():
        client=Client([binary,"mcp",env["WORKBENCH_SOCKET"]])
        try:
            yield client
        finally:
            client.close()
    admin("init","--empty")
    srv=start()
    try:
        code=admin("issue")
        data=http("pair",auth=code,name="test",secret=token)
        bind.update(workspace=data["space"]["workspace"],epoch=data["space"]["epoch"])
        http("pair",auth=code,name="test",secret=token,expected=403)
        http("status",epoch="old",expected=409)
        with connect() as a:
            names={t["name"] for t in a.rpc("tools/list",{})["tools"]}
            assert len(names)==37 and names.isdisjoint({"cancel_task","get_setting","list_agents"})
            a.call("get_setting",key="export_dir",fail=True)
            for uri in ("status","skill/任务创建规范"):
                assert a.rpc("resources/read",{"uri":"workbench://"+uri})["contents"][0]["text"]
            project=a.call("create_project",name="远端试验",color="#335577")["id"]
            board=a.call("create_board",name="开发",color="#446655")["id"]
            mile=a.call("create_milestone",board_id=board,title="验收")["id"]
            args=dict(title="同名",project_id=project,board_id=board,milestone_id=mile,request_id="task-1")
            first=a.call("create_todo",**args)
            now=datetime.now(timezone(timedelta(hours=8))).replace(tzinfo=None)
            assert abs((datetime.fromisoformat(first["created_at"])-now).total_seconds())<10
            assert a.call("create_todo",**args)==first
            a.call("create_todo",title="不应创建",request_id="task-1",fail=True)
            assert a.call("create_todo",title="同名")["id"]!=first["id"]
            day="2026-10-26"
            a.call("complete_todo",id=first["id"],done_at=day+" 15:30:01")
            note=a.call("add_quick_note",date=day,content="独立进程")["id"]
            decision=a.call("create_decision",source_note_id=note,title="试运行")["id"]
            resolved=a.call("resolve_decision",id=decision,resolution="通过",request_id="resolve-1")
            assert resolved==a.call("resolve_decision",id=decision,resolution="通过",request_id="resolve-1")
            written=dict(period_type="day",period_key=day,content="服务端追加",request_id="report-1")
            assert a.call("write_report_section",**written)==a.call("write_report_section",**written)
            folder=a.call("create_link_folder",project_id=project,name="资料")["id"]
            a.call("add_link",folder_id=folder,title="示例",url="https://example.org")
        snap=http("snapshot")
        assert len(snap["summary"]["counts"])==9
        batches=http("changes",dict(after=0))["events"]
        assert any(len(e["rows"])==2 and e["op"]=="resolve-1" for e in batches)
        row=next(r for r in snap["rows"] if r["kind"]=="todos" and r["row"]["id"]==first["id"])
        row["row"]["note"]="客户端补充"
        op={"op":str(uuid.uuid4()),"rows":[row],"after":snap["space"]["cursor"]}
        http("operations",{**op,"after":0},expected=409)
        assert http("receipt",dict(op=op["op"]))["receipt"] is None
        # A disconnect can cancel the request before the handler sees it.
        # Mirror the desktop protocol: check first, retry the identical op
        # only if missing, then recover the committed result by its receipt.
        def send_and_drop(wait_for_headers):
            ctx=ssl.create_default_context(cafile=env["WORKBENCH_CERT"])
            with contextlib.closing(HTTPSConnection(addr,timeout=10,context=ctx)) as raw:
                raw.request("POST","/v1/operations",body=json.dumps({**bind,"data":op}).encode(),
                            headers={"Authorization":"Bearer "+token,"Content-Type":"application/json"})
                if wait_for_headers:
                    # Confirm acceptance without consuming the result body.
                    with raw.getresponse() as accepted:
                        assert accepted.status == 200, ("operations", accepted.status)

        send_and_drop(False)
        ack=http("receipt",dict(op=op["op"]))["receipt"]
        if ack is None:
            send_and_drop(True)
            ack=http("receipt",dict(op=op["op"]))["receipt"]
        assert ack and ack["op"]==op["op"] and ack["seq"]==snap["space"]["cursor"]+1
        assert http("operations",op)==ack
        assert http("receipt",dict(op=op["op"]))["receipt"]==ack
        http("operations",dict(op=str(uuid.uuid4()),rows=[row]),expected=409)
        row["row"]["note"]="内容不一致"
        http("operations",op,expected=422)
        assert len(http("changes",dict(after=snap["space"]["cursor"]))["events"])==1
        admin("snapshot",root/"copy.db")
        exported=subprocess.check_output([binary,"backup-stream"],env=env)
        assert len(exported)>512
        clone={**env,"WORKBENCH_DB":str(root/"restore-test"/"source.db")}
        assert subprocess.run([binary,"restore-stream"],input=exported[:96],env=clone,
                            stderr=subprocess.DEVNULL).returncode!=0
        assert not pathlib.Path(clone["WORKBENCH_DB"]).exists()
        subprocess.run([binary,"restore-stream"],input=exported,env=clone,check=True)
        assert not subprocess.check_output([binary,"devices"],env=clone)
        assert subprocess.run([binary,"restore-stream"],input=exported,env=clone,
                            stderr=subprocess.DEVNULL).returncode!=0
        print("PASS verified backup pipe, truncated archive rejection and no overwrite")
        srv.kill()
        srv.wait()
        srv=start()
        with connect() as b:
            t=b.call("get_todo",id=first["id"])
            assert t["note"]=="客户端补充" and t["done_at"]==day+" 15:30:01"
            assert not b.call("get_todo",id=resolved["spawned_todo_id"])["start_date"]
            assert len(b.call("read_report",period_type="day",period_key=day)["layer_b"])==1
        admin("revoke",did)
        http("status",expected=403)
        srv.terminate()
        srv.wait()
        env["WORKBENCH_DB"]=str(root/"restored.db")
        admin("restore",root/"copy.db")
        srv=start()
        assert not admin("devices")
        with connect() as b:
            assert b.call("get_todo",id=first["id"])["note"]=="客户端补充"
        restored=http("pair",auth=admin("issue"),name="restored",secret=token)
        assert restored["space"]["epoch"]!=bind["epoch"]
        http("snapshot",expected=409)
        assert len(list((root/"backups").glob("*.db")))>=2
        print("PASS: 37 tools, 9 kinds, MCP replay, HTTP replay, stale edits, restart, restore, revocation")
    finally:
        if srv.poll() is None:
            srv.terminate()
            srv.wait()

if __name__=="__main__":
    with tempfile.TemporaryDirectory(prefix="wb-") as tmp:
        exercise(pathlib.Path(tmp),sys.argv[1])
