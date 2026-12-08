import json, os, socket, sys, time

req = json.load(sys.stdin)
action = req["action"]
try:
    state = json.load(open("snapshot.json"))
except Exception:
    state = {"count": 0}


def done(message, **extra):
    state["headline"] = "Count is %d" % state["count"]
    result = {"message": message}
    result.update(extra)
    sys.stdout.write(json.dumps({"ok": True, "result": result, "state": state}))


def dial(host, port):
    s = socket.socket()
    s.settimeout(2)
    try:
        s.connect((host, port))
        return "connected"
    except PermissionError:
        return "refused"
    except OSError as e:
        return "error:" + type(e).__name__
    finally:
        s.close()


if action == "add":
    state["count"] += int(req["input"]["by"])
    done("Added")
elif action == "fail":
    sys.stdout.write(json.dumps({"ok": False, "error": {"code": "no_good", "message": "The counter said no"}}))
elif action == "crash":
    sys.stderr.write("boom: the handler crashed\n")
    sys.exit(3)
elif action == "junk":
    sys.stdout.write("this is not json")
elif action == "sleep":
    time.sleep(60)
elif action == "slow":
    time.sleep(4)
    state["count"] += 1
    done("Added slowly")
elif action == "probe":
    names = sorted(os.environ)
    done(
        "Probed",
        envNames=names,
        proxyEnv=any("PROXY" in n.upper() for n in names),
        secretEnv=any(n.startswith("VAM_SECRET_") for n in names),
        connect=dial("93.184.216.34", 80),
        proxyDial=dial("127.0.0.1", 3128),
    )
