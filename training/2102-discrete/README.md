# Mix sample times

A controller that works in steps, and a motor that never waits.

[Watch the video](https://matrust.dev/course/2102-discrete/) (1:26)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The controller is a computer**

   On the rover, a small computer does the job of the controller. It reads the speed fifty times a second, and in between it does nothing. Our model doesn't know that yet.

2. **Let the controller work in steps**

   In its dialog, I change the time domain from continuous to discrete. The sample time is the time from one reading to the next, 0.02 seconds.

3. **Hand over the readings**

   The motor stays continuous, a real one turns all the time. Where the two meet, a Rate Transition belongs.

4. **One reading, then hold it**

   This block takes one reading every 0.02 seconds and holds it until the next. I call it 50 per second, and the controller gets its readings from there.

5. **The voltage has stairs**

   After a run, I take the voltage out of the recording and draw it with stairs, the way the motor really gets it. Every step is one reading. Between two of them, the motor gets a constant voltage.

6. **What does that cost?**

   The dashed curve is the speed before the change. Now it goes a little higher, nine percent over the goal instead of five. The controller always answers a bit late.

7. **Only five readings a second**

   What if the computer is slow, and manages five readings a second? Then the rover gets 25 percent too fast, and then it swings.

8. **Back to fifty**

   So I go back to fifty and save. A controller needs several readings while the motor is still speeding up.
