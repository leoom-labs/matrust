# Forecast with an ARIMA model

Predict a week of energy and show how sure it is.

[Watch the video](https://matrust.dev/course/1108-forecast/) (1:34)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Will the battery last next week?**

   The rover's battery holds 240 watt hours. In the last days it used about 155, but it has been above 200 before. How much will it need in the next seven days?

2. **Three numbers describe the model**

   ARIMA takes three orders. One day of memory, one difference, because the energy wanders but its changes don't, and no moving average.

3. **Estimate and read the values**

   Estimate. The AR value is 0.59, so more than half of a change carries over to the next day. The constant is far from certain, its p value is 0.8. There's no steady trend.

4. **Look at what is left**

   Residuals are what the model couldn't explain. They should look like noise, with no pattern. The Ljung-Box test looks for one and finds none: p is 0.63.

5. **Forecast seven days**

   Set the horizon to 7, one value for each day of the week, and forecast.

6. **Read the bounds, too**

   The forecast stays near 155 watt hours. The dashed bounds should hold each day in 95 of 100 cases, and they open up day by day. On day seven they go from 136 to 174.

7. **Save it, and plan with the upper bound**

   Export it and keep the three numbers of the model. As plain numbers, other programs can read them, too. Plan with the upper bound: 174 of 240 watt hours. The battery will last through every day of that week.
