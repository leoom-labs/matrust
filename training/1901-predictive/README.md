# Let the controller look ahead

Build a predictive controller for a motor and try it out.

[Watch the video](https://matrust.dev/course/1901-predictive/) (1:30)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A PID controller sees only the present**

   A PID controller reacts to the error it has now. Predictive control calculates the next second in advance. For that it needs a model, and we have one of the motor.

2. **Give the app a plant**

   In MPC Designer, the thing we control is called the plant. Ours is the motor, and Create controller builds a first controller around it, which we adjust next.

3. **Decide twenty times a second**

   The sample time is the pause between two decisions. We take 0.05 seconds, the motor needs about four times as long to react.

4. **Choose how far it looks**

   The prediction horizon says how far it looks ahead: 20 steps are one second. With a control horizon of 3 it plans three changes, then it holds the voltage. Apply takes that over.

5. **Send it on a test drive**

   A scenario is a test drive on the computer. 31 samples are one and a half seconds, and the reference is the speed we want, 1 metre per second. Now run it.

6. **The speed arrives**

   Here's the drive. Reference is what we asked for, the curve is the motor. After half a second it's nearly there.

7. **The voltage behind it**

   The second tab, Manipulated variables, shows the voltage. It climbs to 21 volts and comes back to 19. The controller uses only the first change of each plan, then it plans again.

8. **Keep the numbers**

   The model goes into a file, together with the sample time and both horizons, enough to build the same controller again.
