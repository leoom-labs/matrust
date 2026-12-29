# Tune a PID controller

Let the rover hold its speed by itself.

[Watch the video](https://matrust.dev/course/1806-tune-pid/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Hold the speed**

   On a hill the same voltage gives less speed. A controller compares the speed we want with the speed we have, and corrects the voltage. This circle is called a closed loop.

2. **Tell the app about the motor**

   The PID Tuner needs the two numbers from our measurement, the gain on top and the time constant below. The one behind it always stands there in this formula.

3. **Choose P and I**

   Now pick the letters. P reacts to the error of this moment. I adds up the errors of the past, so not even a small one can stay. D reacts to how fast the error changes, and we leave it out for now.

4. **The first proposal is careful**

   This is the speed after we ask for one metre per second. It creeps up and needs a whole minute.

5. **Make it faster**

   Pull the slider for the response time to the right, all the way to faster. Now it takes half a second, but the speed shoots 14 percent past the target. That is called overshoot.

6. **Make it calmer**

   Now pull the second slider, because more robustness takes the overshoot away. The rover is at its speed after 0.4 seconds, and the dashed line shows how it was before.

7. **Read the two gains**

   Here are the numbers the rover needs, almost 38 for P and 192 for I.

8. **Save round numbers**

   We round them to 40 and 200 and save them in pid.mat. A good controller doesn't depend on the last digit.
