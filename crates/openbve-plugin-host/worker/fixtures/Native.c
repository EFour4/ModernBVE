// Independent x86 ABI probe. The .def exposes undecorated stdcall names.
typedef struct { int brake, power, ats, b67, cars; } Specs;
typedef struct { int type, aspect; float distance; int optional; } Beacon;
typedef struct {
    double location;
    float speed;
    int time;
    float bc, mr, er, bp, sap, current;
} State;
typedef struct { int brake, power, reverser, constantSpeed; } Handles;
static int values[25];

int __stdcall GetPluginVersion(void) { return 131072; }
void __stdcall Load(void) { values[0] = 1; }
void __stdcall SetVehicleSpec(Specs s) {
    values[1] = s.brake;
    values[2] = s.power;
    values[3] = s.ats;
    values[4] = s.b67;
    values[5] = s.cars;
}
void __stdcall Initialize(int mode) { values[6] = mode; }
void __stdcall SetPower(int value) { values[7] = value; }
void __stdcall SetBrake(int value) { values[8] = value; }
void __stdcall SetReverser(int value) { values[9] = value; }
void __stdcall KeyDown(int value) { values[10] = value; }
void __stdcall KeyUp(int value) { values[11] = value; }
void __stdcall HornBlow(int value) { values[12] = value; }
void __stdcall DoorOpen(void) { values[13]++; }
void __stdcall DoorClose(void) { values[14]++; }
void __stdcall SetSignal(int aspect) { values[15] = aspect; }
void __stdcall SetBeaconData(Beacon b) {
    values[16] = b.type;
    values[17] = b.optional;
    values[18] = b.aspect;
    values[19] = (int)b.distance;
}

Handles __stdcall Elapse(State s, int *panel, int *sound) {
    Handles result = {3, 0, 1, 1};
    values[20] = (int)s.location;
    values[21] = (int)s.speed;
    values[22] = s.time;
    values[23] = (int)s.bc;
    if (++values[24] == 1) sound[7] = 1;
    for (int i = 0; i < 25; i++) panel[i] = values[i];
    return result;
}
// A normal unload must not dispatch Dispose (Win32PluginProxy.cs:175-188).
// Exit just the probe worker if asked to exercise that distinction.
extern void __cdecl _exit(int);
void __stdcall Dispose(void) { if (values[10] == 97) _exit(97); }
// Exercise a legacy DLL that wedges inside process detach under loader lock.
__declspec(dllimport) void __stdcall Sleep(unsigned long ms);
int __stdcall DllMain(void *module, unsigned long reason, void *reserved) {
    (void)module;
    (void)reserved;
    if (reason == 0 && values[10] == 98) Sleep(10000);
    return 1;
}
