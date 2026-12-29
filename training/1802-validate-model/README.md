# Check a model on fresh data

Find out if a model has learnt the rover or only the noise.

[Watch the video](https://matrust.dev/course/1802-validate-model/) (1:14)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A good fit can fool you**

   Our model fits the test drive. But a model can also learn the noise of one drive by heart, and then fail on the next.

2. **One half builds, the other checks**

   So the app splits the drive. The first 15 seconds build the model. The last 15 are kept back for the check, which is called validation.

3. **The score that counts**

   This fit comes from the second half, from readings the model has never seen. It still reaches 98 percent.

4. **What the model can't explain**

   Now take the measured speed and subtract what the model expected. The rest is called the residual. After a good model, only noise is left.

5. **Is there a pattern left?**

   The upper plot compares the residual with itself a few readings later. Noise stays inside this band. The first two values stick out, so a small pattern is left.

6. **Does the voltage explain more?**

   The lower plot compares the rest with the voltage. Everything is inside the band, so the way from voltage to speed is right.

7. **What that tells us**

   An ARX model mixes the noise of the sensor into the motion. That is the small pattern above, and we can live with it.

8. **Save the model with its score**

   Export puts the model into the Workspace. We keep its numbers and the fit together in one file. A model without its score is hard to trust a year later.
