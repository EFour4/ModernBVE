// Host and car test doubles. The generator injects the actual train.dat
// switch arm and links the original BVEMotorSound.Update implementation.
using System;
using System.Globalization;
using System.IO;
using OpenBveApi.Hosts;
using OpenBveApi.Math;
using SoundManager;
using TrainManager.Car;
using TrainManager.Motor;

namespace OpenBveApi.Hosts { public enum HostApplication { OpenBve } }
namespace OpenBveApi.Math { public struct Vector3 {} }
namespace SoundManager {
    public class SoundBuffer { public int Index; }
    public class SoundSource { public double Pitch, Volume; }
}
namespace TrainManager.Car {
    public class CarBase {
        public bool ProvidesPower = true;
        public double CurrentAcceleration, CurrentSpeed, PerceivedSpeed;
        public double MaximumPossibleAcceleration = 2.0;
        public CarBase TractionModel => this;
        public CarBase Specs => this;
        public CarBase baseTrain => this;
        public CarBase Handles => this;
        public CarBase Brake => this;
        public int Actual => 1;
        public CarBase CarBrake => this;
        public double DecelerationAtServiceMaximumPressure(int notch, double speed) => 1.5;
    }
}
namespace TrainManager {
    public class TrainManagerBase {
        public static TrainManagerBase currentHost = new TrainManagerBase();
        public HostApplication Application => HostApplication.OpenBve;
        public void StopSound(SoundSource source) {}
        public SoundSource PlaySound(SoundBuffer buffer, double pitch, double gain,
                                     Vector3 position, CarBase car, bool loop) =>
            new SoundSource { Pitch = pitch, Volume = gain };
    }
}

class Reference {
    static void Main(string[] args) {
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        var Lines = File.ReadAllLines(args[0]);
        for (int i = 0; i < Lines.Length; ++i) Lines[i] = Lines[i].Split(';')[0].Trim();
        // INITIALIZE_TABLES
        for (int i = 0; i < Lines.Length; ++i) {
            int n = 0;
            switch (Lines[i].ToLowerInvariant()) {
                // MOTOR_CASES
            }
        }
        var car = new CarBase();
        var motor = new BVEMotorSound(car, 18.0, Tables);
        int rows = 0;
        foreach (var table in motor.Tables) {
            rows = Math.Max(rows, table.Entries.Length);
            for (int i = 0; i < table.Entries.Length; ++i) {
                int id = table.Entries[i].SoundIndex;
                // Supply one buffer per nonnegative table entry to isolate
                // train.dat selection from the separate sound.cfg loader.
                if (id >= 0) table.Entries[i].Buffer = new SoundBuffer { Index = id };
            }
        }
        using (var output = new StreamWriter(args[1])) {
            for (int i = 0; i <= 2 * rows + 2; ++i) {
                car.CurrentSpeed = car.PerceivedSpeed = (i % 2 == 1 ? -i : i) / 36.0;
                foreach (double acceleration in new double[] { 0.5, -1, 0 }) {
                    car.CurrentAcceleration = acceleration;
                    motor.Update(1.0/120);
                    output.Write("{0:R} {1:R}",car.PerceivedSpeed,acceleration);
                    for (int h = 0; h < 2; ++h) {
                        var t = motor.Tables[h + (acceleration < 0 ? 2 : 0)];
                        if (t.Source == null) output.Write(" -1 0 0");
                        else output.Write(" {0} {1:R} {2:R}",t.Buffer.Index,t.Source.Pitch,t.Source.Volume);
                    }
                    output.WriteLine();
                }
            }
        }
    }
}
