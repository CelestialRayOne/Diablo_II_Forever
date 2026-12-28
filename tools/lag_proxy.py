"""A relay that makes a local connection behave like a bad one.
usage: lag_proxy.py listen_port server_port ping_ms [jitter_ms] [loss_percent] [outage_s] [seed]
An outage stops all traffic for that long, OUTAGE_AT seconds after the connection; nothing is lost.
TCP hides a lost packet by sending it again: everything behind it waits. So a "loss" here holds the line for the
time of a resend (Windows waits at least 300 ms), and nothing is reordered."""
import queue,random,socket,sys,threading,time

OUTAGE_AT=35
class Lag:
    def __init__(s,listen,target,ping,jitter=0,loss=0,outage=0,seed=1):
        s.outage=outage; s.start=None
        s.target,s.ping,s.jitter,s.loss=target,ping/1000,jitter/1000,loss/100
        s.random=random.Random(seed); s.lock=threading.Lock(); s.losses=0; s.chunks=0
        s.sock=socket.socket(); s.sock.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
        s.sock.bind(("127.0.0.1",listen)); s.sock.listen(8)
        threading.Thread(target=s.accept,daemon=True).start()
    def accept(s):
        while True:
            try: client,_=s.sock.accept()
            except OSError: return
            try: server=socket.create_connection(("127.0.0.1",s.target))
            except OSError: client.close(); continue
            s.start=time.perf_counter()
            for a,b in((client,server),(server,client)):
                a.setsockopt(socket.IPPROTO_TCP,socket.TCP_NODELAY,1); s.pipe(a,b)
    def due(s,now):
        with s.lock:
            wait=s.ping/2+s.random.uniform(0,s.jitter); s.chunks+=1
            if s.random.random()<s.loss: wait+=max(.3,1.5*s.ping); s.losses+=1
        at=now+wait; dark=s.start+OUTAGE_AT
        return dark+s.outage if s.outage and dark<=at<dark+s.outage else at
    def pipe(s,a,b):
        line=queue.Queue()
        def read():
            last=0
            while True:
                try: data=a.recv(65536)
                except OSError: data=b""
                last=max(last,s.due(time.perf_counter())); line.put((last,data))
                if not data: return
        def write():
            while True:
                at,data=line.get(); wait=at-time.perf_counter()
                if wait>0: time.sleep(wait)
                try:
                    if not data: b.shutdown(socket.SHUT_WR); return
                    b.sendall(data)
                except OSError: a.close(); return
        for f in(read,write): threading.Thread(target=f,daemon=True).start()
    def close(s): s.sock.close()

class Cut:
    """A line that is cut `at` seconds after the first connection; for `length` seconds nobody gets through."""
    def __init__(s,listen,target,at,length):
        s.target,s.at,s.length,s.start,s.open=target,at,length,None,[]
        s.sock=socket.socket(); s.sock.bind(("127.0.0.1",listen)); s.sock.listen(8)
        for f in(s.accept,s.cut): threading.Thread(target=f,daemon=True).start()
    def dark(s): return s.start and s.at<=time.time()-s.start<s.at+s.length
    def accept(s):
        while True:
            try: a,_=s.sock.accept()
            except OSError: return
            if s.dark(): a.close(); continue
            b=socket.create_connection(("127.0.0.1",s.target)); s.start=s.start or time.time(); s.open+=[a,b]
            print("line up",flush=True)
            for x,y in((a,b),(b,a)):
                x.setsockopt(socket.IPPROTO_TCP,socket.TCP_NODELAY,1); threading.Thread(target=s.pipe,args=(x,y),daemon=True).start()
    def pipe(s,a,b):
        try:
            while d:=a.recv(65536): b.sendall(d)
        except OSError: pass
        for x in(a,b):
            try: x.shutdown(2)
            except OSError: pass
    def cut(s):
        while not s.dark(): time.sleep(.05)
        print("line cut",flush=True)
        for x in s.open:
            try: x.shutdown(2)
            except OSError: pass
    def close(s): s.sock.close()

if __name__=="__main__":
    n=[float(x) for x in sys.argv[1:]]; Lag(int(n[0]),int(n[1]),*n[2:6],*map(int,n[6:]))
    while True: time.sleep(3600)
