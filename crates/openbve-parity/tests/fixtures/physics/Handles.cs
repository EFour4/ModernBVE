// Compile alongside the unmodified TrainManager/Handles/CabHandles.cs.
// These adapters stand in for the sound, AI and input infrastructure. Only
// the upstream ControlDown/ControlUp methods decide where to step the notch.
using System;
using System.IO;
using OpenBveApi.Interface;

namespace OpenBveApi.Interface {
    public static class Translations {
        public enum Command {
            SinglePower, SingleNeutral, SingleBrake, SingleEmergency, HoldBrake,
            PowerIncrease, PowerDecrease, BrakeIncrease, BrakeDecrease, BrakeEmergency,
            LocoBrakeIncrease, LocoBrakeDecrease, PowerAnyNotch, BrakeAnyNotch,
            ReverserAnyPosition, ReverserForward, ReverserBackward
        }
    }
    public struct Control { public Translations.Command Command; public int Option; }
}
namespace TrainManager.Handles {
    public enum HandleType { SingleHandle }
    public enum LocoBrakeType { None }
    public enum ReverserPosition { Neutral }
    public class AbstractHandle {
        public int Driver, MaximumNotch;
        public bool ContinuousMovement;
        public void ApplyState(int value, bool relative) {
            Driver = Math.Min(MaximumNotch, Math.Max(0, (relative ? Driver : 0) + value));
        }
        public void ApplyState(AirBrakeHandleState state) {}
    }
    public class AirBrakeHandle : AbstractHandle {}
    public class LocoAirBrakeHandle : AbstractHandle {}
    public class AbstractReverser : AbstractHandle { public void ApplyState(ReverserPosition p) {} }
    public class HoldBrakeHandle {
        public bool Driver;
        public void ApplyState(bool enabled) { Driver = enabled; }
    }
    public class EmergencyHandle {
        public bool Driver;
        public AbstractHandle Power, Brake;
        public HoldBrakeHandle Hold;
        public void Apply() {
            Power.ApplyState(0, false);
            Brake.ApplyState(Brake.MaximumNotch, true);
            Hold.Driver = false;
            Driver = true;
        }
        public void Release() { Driver = false; }
    }

    public class Run {
        public static void Main(string[] args) {
            var c = new CabHandles {
                Power = new AbstractHandle { MaximumNotch = 4 },
                Brake = new AbstractHandle { MaximumNotch = 7 },
                HandleType = HandleType.SingleHandle, HasHoldBrake = true,
                HoldBrake = new HoldBrakeHandle()
            };
            c.EmergencyBrake = new EmergencyHandle { Power=c.Power, Brake=c.Brake, Hold=c.HoldBrake };
            using (var output = new StreamWriter(args[0])) {
                output.NewLine = "\n";
                foreach (char step in "ZZZZZQQQQQQQQQQQQQ1ZZZZZZZZZZZAQQAHZH1AAAAAAAAAA".ToCharArray()) {
                    var command = step == 'Z' ? Translations.Command.SinglePower :
                        step == 'Q' ? Translations.Command.SingleBrake :
                        step == 'A' ? Translations.Command.SingleNeutral :
                        step == 'H' ? Translations.Command.HoldBrake : Translations.Command.SingleEmergency;
                    var input = new Control { Command = command };
                    c.ControlDown(input);
                    c.ControlUp(input);
                    output.WriteLine("{0} {1} {2} {3} {4}", command, c.Power.Driver,
                        c.Brake.Driver, c.HoldBrake.Driver ? 1 : 0, c.EmergencyBrake.Driver ? 1 : 0);
                }
            }
        }
    }
}
