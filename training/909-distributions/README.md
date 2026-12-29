# Get a feeling for distributions

Change the numbers and watch what they do to a motor's life.

[Watch the video](https://matrust.dev/course/909-distributions/) (1:15)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Two numbers from a life test**

   A life test of the rover's motor left us two numbers: a scale of 2378 hours and a shape of 3.1. What do they say about the next motor?

2. **Open Probability Distributions**

   Ctrl+K and "probability" open an app that draws any distribution. We scroll down the list of families and choose Weibull, the one that suited our motors.

3. **Type the scale and the shape**

   A is the scale in hours, so our 2378 goes in there, and B is the shape. The curve changes as soon as you type. Most motors fail somewhere around 2000 hours.

4. **Pull on the shape**

   Now drag the shape down to about one, and the hump is gone. These motors fail by chance, no matter how old they are. Back at 3.1 they wear out.

5. **How many live 1000 hours?**

   Switch to cdf, the share of all motors that has failed so far. At 1000 hours that's 6.5 percent, so more than 93 percent live longer.

6. **Ask the other way round**

   When have 10 percent failed? Type 0.1 as the probability, and the answer is about 1160 hours. If one failure in ten is too much for you, change the motors before that.
