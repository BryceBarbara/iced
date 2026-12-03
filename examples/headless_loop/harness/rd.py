"""Minimal D-Bus client: one connection holding a mutter RemoteDesktop session,
playing a fixed input script (keysyms, relative pointer motion, a click)."""
import os, socket, struct, sys, time

class Bus:
    def __init__(self):
        addr = os.environ['DBUS_SESSION_BUS_ADDRESS'].split(';')[0]
        kv = dict(p.split('=', 1) for p in addr.split(':', 1)[1].split(','))
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect('\0' + kv['abstract'] if 'abstract' in kv else kv['path'])
        self.s.sendall(b'\0AUTH EXTERNAL ' + str(os.getuid()).encode().hex().encode() + b'\r\n')
        assert self.s.recv(4096).startswith(b'OK'), 'auth'
        self.s.sendall(b'BEGIN\r\n')
        self.serial = 0
        self.call('org.freedesktop.DBus', '/org/freedesktop/DBus', 'org.freedesktop.DBus', 'Hello')

    @staticmethod
    def pad(b, n):
        return b + b'\0' * (-len(b) % n)

    def body(self, sig, args):
        b = b''
        for t, v in zip(sig, args):
            if t == 'u': b = self.pad(b, 4) + struct.pack('<I', v)
            elif t == 'i': b = self.pad(b, 4) + struct.pack('<i', v)
            elif t == 'b': b = self.pad(b, 4) + struct.pack('<I', 1 if v else 0)
            elif t == 'd': b = self.pad(b, 8) + struct.pack('<d', v)
            else: raise ValueError(t)
        return b

    def call(self, dest, path, iface, member, sig='', *args):
        self.serial += 1
        body = self.body(sig, args)
        fields = b''
        def field(code, t, val):
            nonlocal fields
            fields = self.pad(fields, 8) + bytes([code]) + bytes([1]) + t.encode() + b'\0'
            if t == 'g':
                fields += bytes([len(val)]) + val.encode() + b'\0'
            else:
                fields = self.pad(fields, 4) + struct.pack('<I', len(val)) + val.encode() + b'\0'
        field(1, 'o', path); field(2, 's', iface); field(3, 's', member); field(6, 's', dest)
        if sig: field(8, 'g', sig)
        head = b'l\x01\x00\x01' + struct.pack('<III', len(body), self.serial, len(fields)) + fields
        self.s.sendall(self.pad(head, 8) + body)
        return self.reply(self.serial)

    def recv(self, n):
        b = b''
        while len(b) < n:
            c = self.s.recv(n - len(b)); assert c, 'eof'; b += c
        return b

    def reply(self, serial):
        while True:
            fixed = self.recv(16)
            mtype = fixed[1]
            blen, _, flen = struct.unpack('<III', fixed[4:16])
            fields = self.recv(flen + (-(16 + flen) % 8))[:flen]
            body = self.recv(blen)
            rs, i = None, 0
            while i < flen:
                i += -i % 8
                code, slen = fields[i], fields[i + 1]
                t = chr(fields[i + 2]); i += 3 + slen
                if t == 'g':
                    i += 2 + fields[i]
                else:
                    i += -i % 4
                    if t == 'u':
                        val = struct.unpack('<I', fields[i:i + 4])[0]; i += 4
                        if code == 5: rs = val
                    else:
                        ln = struct.unpack('<I', fields[i:i + 4])[0]; i += 5 + ln
            if rs == serial:
                if mtype == 3: raise RuntimeError(body)
                return body

def main():
    bus = Bus()
    rd = ('org.gnome.Mutter.RemoteDesktop', '/org/gnome/Mutter/RemoteDesktop')
    b = bus.call(rd[0], rd[1], rd[0], 'CreateSession')
    ln = struct.unpack('<I', b[:4])[0]; path = b[4:4 + ln].decode()
    S = rd[0] + '.Session'
    call = lambda m, sig='', *a: bus.call(rd[0], path, S, m, sig, *a)
    call('Start')
    print('session', path, flush=True)
    # Wait for the app to be up (the caller starts it once this line prints).
    time.sleep(float(sys.argv[1]) if len(sys.argv) > 1 else 3)
    def key(k):
        call('NotifyKeyboardKeysym', 'ub', k, True); time.sleep(0.05)
        call('NotifyKeyboardKeysym', 'ub', k, False); time.sleep(0.2)
    def move(dx, dy):
        call('NotifyPointerMotionRelative', 'dd', float(dx), float(dy)); time.sleep(0.1)
    for k in (0x68, 0x65, 0x6c, 0x6c, 0x6f): key(k)
    key(0xff08)
    for _ in range(3): key(0xff52)
    move(-2000, -2000); move(200, 150); move(30, 20); move(30, 20)
    call('NotifyPointerButton', 'ib', 272, True); time.sleep(0.05)
    call('NotifyPointerButton', 'ib', 272, False); time.sleep(0.2)
    move(300, 200); move(20, 10)
    time.sleep(1.3)
    key(0xff1b)
    time.sleep(1.0)
    print('script done', flush=True)

main()
