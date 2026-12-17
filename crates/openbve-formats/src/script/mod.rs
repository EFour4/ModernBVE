//! FunctionScript bytecode for animated assets. The compiler has the native
//! variable catalogue from `reference/OpenBVE-master/source/OpenBveApi/FunctionScripts/FunctionScript.cs`
//! and `reference/OpenBVE-master/source/OpenBveApi/FunctionScripts/Instructions.cs`.
//! The simulator supplies train, camera, signal and weather values as in
//! `reference/OpenBVE-master/source/OpenBVE/Game/ObjectManager/AnimatedObjects/FunctionScripts.cs`.
//! Host queries remain distinct for indexed and aggregate operations.

pub use crate::common::FunctionScriptProgram;

macro_rules! variables {
    ($($variant:ident, $indexed:literal, $($name:literal)|+;)+) => {
        /// Simulator query identified by the reference instruction name.
        #[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
        pub enum Variable { $($variant,)+ }
        impl Variable {
            pub fn from_token(lowercase:&str)->Option<Self>{
                match lowercase {
                    $($($name)|+ => Some(Self::$variant),)+
                    _ => None,
                }
            }
            pub fn indexed(self)->bool {
                match self {$(Self::$variant => $indexed,)+}
            }
        }
    }
}

variables! {
    TimeSecondsSinceMidnight, false, "time";
    TimeHourDigit, false, "hour";
    TimeMinuteDigit, false, "minute";
    TimeSecondDigit, false, "second";
    CameraDistance, false, "cameradistance";
    CameraXDistance, false, "cameraxdistance";
    CameraYDistance, false, "cameraydistance";
    CameraZDistance, false, "camerazdistance";
    BillboardX, false, "billboardx";
    BillboardY, false, "billboardy";
    CameraView, false, "cameramode";
    CameraCar, false, "cameracar";
    PlayerTrain, false, "playertrain";
    TrainCars, false, "cars";
    TrainDestination, false, "destination";
    TrainLength, false, "length";
    TrainSpeed, false, "speed";
    TrainSpeedOfCar, true, "speedindex";
    TrainSpeedometer, false, "speedometer";
    TrainSpeedometerOfCar, true, "speedometerindex";
    TrainAcceleration, false, "acceleration";
    TrainAccelerationOfCar, true, "accelerationindex";
    TrainAccelerationMotor, false, "accelerationmotor";
    TrainAccelerationMotorOfCar, true, "accelerationmotorindex";
    TrainMotorDeceleration, false, "decelerationmotor";
    TrainMotorDecelerationOfCar, true, "decelerationmotorindex";
    TrainDistance, false, "distance";
    PlayerTrainDistance, false, "playerdistance";
    TrainDistanceToCar, true, "distanceindex";
    PlayerTrackDistance, false, "playertrackdistance";
    TrainTrackDistance, false, "trackdistance";
    FrontAxleCurveRadius, false, "frontaxlecurveradius";
    FrontAxleCurveRadiusOfCar, true, "frontaxlecurveradiusindex";
    RearAxleCurveRadius, false, "rearaxlecurveradius";
    RearAxleCurveRadiusOfCar, true, "rearaxlecurveradiusindex";
    CurveRadius, false, "curveradius" | "radius";
    CurveRadiusOfCar, true, "curveradiusindex" | "radiusindex";
    CurveCant, false, "curvecant" | "cant";
    CurveCantOfCar, true, "curvecantindex" | "cantindex";
    Pitch, false, "pitch";
    PitchOfCar, true, "pitchindex";
    Odometer, false, "odometer";
    OdometerOfCar, true, "odometerindex";
    TrainTrackDistanceToCar, true, "trackdistanceindex";
    Doors, false, "doors";
    DoorsIndex, true, "doorsindex";
    LeftDoors, false, "leftdoors";
    LeftDoorsIndex, true, "leftdoorsindex";
    RightDoors, false, "rightdoors";
    RightDoorsIndex, true, "rightdoorsindex";
    LeftDoorsTarget, false, "leftdoorstarget";
    LeftDoorsTargetIndex, true, "leftdoorstargetindex";
    RightDoorsTarget, false, "rightdoorstarget";
    RightDoorsTargetIndex, true, "rightdoorstargetindex";
    LeftDoorButton, false, "doorbuttonl" | "leftdoorbutton";
    RightDoorButton, false, "doorbuttonr" | "rightdoorbutton";
    PilotLamp, false, "pilotlamp";
    PassAlarm, false, "passalarm";
    StationAdjustAlarm, false, "stationadjustalarm";
    Headlights, false, "headlights";
    ReverserNotch, false, "reversernotch";
    PowerNotch, false, "powernotch";
    PowerNotches, false, "powernotches";
    BrakeNotch, false, "brakenotch";
    LocoBrakeNotch, false, "locobrakenotch";
    BrakeNotches, false, "brakenotches";
    BrakeNotchLinear, false, "brakenotchlinear";
    BrakeNotchesLinear, false, "brakenotcheslinear";
    EmergencyBrake, false, "emergencybrake";
    Klaxon, false, "horn" | "klaxon";
    PrimaryKlaxon, false, "primaryhorn" | "primaryklaxon";
    SecondaryKlaxon, false, "secondaryhorn" | "secondaryklaxon";
    MusicKlaxon, false, "musichorn" | "musicklaxon";
    HasAirBrake, false, "hasairbrake";
    HoldBrake, false, "holdbrake";
    HasHoldBrake, false, "hasholdbrake";
    ConstSpeed, false, "constspeed";
    HasConstSpeed, false, "hasconstspeed";
    BrakeMainReservoir, false, "mainreservoir";
    BrakeMainReservoirOfCar, true, "mainreservoirindex";
    BrakeEqualizingReservoir, false, "equalizingreservoir";
    BrakeEqualizingReservoirOfCar, true, "equalizingreservoirindex";
    BrakeBrakePipe, false, "brakepipe";
    BrakeBrakePipeOfCar, true, "brakepipeindex";
    BrakeBrakeCylinder, false, "brakecylinder";
    BrakeBrakeCylinderOfCar, true, "brakecylinderindex";
    BrakeStraightAirPipe, false, "straightairpipe";
    BrakeStraightAirPipeOfCar, true, "straightairpipeindex";
    SafetyPluginAvailable, false, "hasplugin";
    SafetyPluginState, true, "pluginstate" | "ats";
    TimetableVisible, false, "timetable";
    Panel2Timetable, false, "panel2timetable";
    DistanceNextStation, false, "distancenextstation";
    DistanceLastStation, false, "distancelaststation";
    StopsNextStation, false, "stopsnextstation";
    DistanceStation, true, "distancestationindex";
    StopsStation, true, "stopsstationindex";
    TerminalStation, false, "terminalstation";
    NextStation, false, "nextstation";
    NextStationStop, false, "nextstationstop";
    RouteLimit, false, "routelimit";
    SectionAspectNumber, false, "section" | "sectionaspectnumber";
    SectionLimit, false, "sectionlimit";
    CurrentObjectState, false, "currentstate";
    RainDrop, true, "raindrop";
    SnowFlake, true, "snowflake";
    WiperPosition, false, "wiperposition";
    WiperState, false, "wiperstate";
    BrightnessOfCar, true, "brightnessindex";
    TrainCarNumber, false, "carnumber";
    WheelRadius, false, "wheelradius";
    WheelRadiusOfCar, true, "wheelradiusindex";
    WheelSlip, false, "wheelslip";
    WheelSlipCar, true, "wheelslipindex";
    Sanders, false, "sanders";
    SandLevel, false, "sandlevel";
    SandShots, false, "sandshots";
    DSD, false, "dsd" | "driversupervisiondevice";
    AmbientTemperature, false, "ambienttemperature";
    FrontCoupler, false, "frontcoupler";
    FrontCouplerIndex, true, "frontcouplerindex";
    // Implemented by the simulator's interpreter but absent from its string switch.
    RearCoupler, false, "rearcoupler";
    RearCouplerIndex, true, "rearcouplerindex";
    LocoBrakeNotches, false, "locobrakenotches";
    EngineRunning, false, "enginerunning";
    EngineRunningCar, true, "enginerunningindex";
    EngineRPM, false, "enginerpm";
    EngineRPMCar, true, "enginerpmindex";
    EnginePowerCar, true, "enginepowerindex";
    FuelLevel, false, "fuellevel";
    FuelLevelCar, true, "fuellevelindex";
    Amps, false, "amps";
    AmpsCar, true, "ampsindex";
    PantographState, false, "pantographstate";
    PantographStateOfCar, true, "pantographstateindex";
    OverheadVolts, false, "overheadvolts";
    OverheadVoltsTarget, true, "overheadvoltsindex";
    ThirdRailVolts, false, "thirdrailvolts";
    ThirdRailVoltsTarget, true, "thirdrailvoltsindex";
    FourthRailVolts, false, "fourthrailvolts";
    FourthRailVoltsTarget, true, "fourthrailvoltsindex";
    OverheadHeight, false, "overheadheight";
    OverheadHeightTarget, true, "overheadheightindex";
    ThirdRailHeight, false, "thirdrailheight";
    ThirdRailHeightTarget, true, "thirdrailheightindex";
    FourthRailHeight, false, "fourthrailheight";
    FourthRailHeightTarget, true, "fourthrailheightindex";
    OverheadAC, false, "overheadac";
    ThirdRailAC, false, "thirdrailac";
    FourthRailAC, false, "fourthrailac";
    OverheadAmps, false, "overheadamps";
    OverheadAmpsTarget, true, "overheadampsindex";
    ThirdRailAmps, false, "thirdrailamps";
    ThirdRailAmpsTarget, true, "thirdrailampsindex";
    FourthRailAmps, false, "fourthrailamps";
    FourthRailAmpsTarget, true, "fourthrailampsindex";
    CylinderCocksStateOfCar, true, "cylindercocksstateindex";
    BlowersStateOfCar, true, "blowerssstateindex" | "blowersstateindex";
    TenderWaterOfCar, true, "tenderwaterindex" | "tenderwaterstateindex";
    BoilerPressureOfCar, true, "boilerpressureindex";
    TrackNumber, false, "railnumber" | "tracknumber";
    TrackNumberIndex, true, "railnumberindex" | "tracknumberindex";
    TotalStates, false, "totalstates";
    TrainCarMass, false, "carmass";
    TrainCarMassIndex, true, "carmassindex";
}

/// Indexed car queries use signed indices. Negative numbers are relative
/// to the end of the train, whereas plugin and weather indices are absolute.
/// The host owns these bounds and returns zero for unavailable panel entries.
pub trait ScriptHost {
    fn query(&mut self, variable: Variable, index: Option<i32>) -> f64;
    /// Animated assets supply the current follower position so the host can
    /// evaluate distance and route queries at the correct point on the track.
    fn query_at_track(
        &mut self,
        variable: Variable,
        index: Option<i32>,
        _position: openbve_math::TrackDistance,
    ) -> f64 {
        self.query(variable, index)
    }
    /// Return a shared stream for OpenBVE-style draw ordering. By default
    /// standalone evaluation uses the script state's local replay stream.
    fn random(&mut self) -> Option<&mut ScriptRandom> {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Instruction {
    Constant(f64),
    Pi,
    Value,
    Delta,
    Query(Variable),
    Copy,
    Swap,
    Add,
    Subtract,
    Negate,
    Multiply,
    Divide,
    Reciprocal,
    Power,
    Increment,
    Decrement,
    MultiplyAdd,
    Random,
    RandomInt,
    FixedRandom,
    FixedRandomInt,
    Quotient,
    Mod,
    Floor,
    Ceiling,
    Round,
    Min,
    Max,
    Abs,
    Sign,
    Exp,
    Log,
    Sqrt,
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Atan2,
    Equal,
    Unequal,
    Less,
    Greater,
    LessEqual,
    GreaterEqual,
    Conditional,
    Not,
    And,
    Or,
    Nand,
    Nor,
    Xor,
}
mod compiler;
mod damping;
mod optimizer;
mod random;
mod vm;
pub use damping::Damping;
pub use random::ScriptRandom;
pub use vm::ScriptState;
