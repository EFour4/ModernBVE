// Only needed for the two TrackFollower overloads in Runtime/Train/VehicleState.cs
// when compiling the runtime subset. The bridge uses the radius/cant/pitch overload.
// Use build.ps1 -Api for plugins depending on the full Routes implementation.
namespace OpenBveApi.Routes
{
    public class TrackFollower
    {
        public double Pitch, CurveRadius, CurveCant, AdhesionMultiplier;
        public int RainIntensity;
    }
}
