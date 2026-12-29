# Test if a series is stationary

Use a unit root test and a first difference before a forecast.

[Watch the video](https://matrust.dev/course/1106-stationary/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Energy per day, for 200 days**

   Before we can forecast the rover's energy, we need to know what kind of series it is. This is the energy per day in watt hours. It climbs, then it drops, and it doesn't come back to one level.

2. **What stationary means**

   A series is stationary when its level and its spread stay the same over time. Then its past is a good guide for the future. This one doesn't look like it, but looks can fool you, so let's test it.

3. **Ask the ADF test**

   The ADF test starts from a claim: the series has a unit root, so it wanders and keeps every push it gets. Run the test and read the row for the energy.

4. **Not stationary**

   The p value is 0.30, far above 5 percent. So h is zero, and we can't reject the claim. The energy wanders.

5. **Look at the changes instead**

   Now take the change from one day to the next. That's the first difference. Add it, and now we get a series that swings around zero.

6. **Test the changes**

   Run the same test on the changes. This time p is only 0.001 and h is one, so we can reject the claim. The changes are stationary.

7. **One difference is enough**

   So a model should work on the changes and add them up at the end. Stop at the first difference that passes the test, because one more would only make the noise larger.
