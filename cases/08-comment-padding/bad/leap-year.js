/**
 * This function is a helper utility that is responsible for leap years.
 * It is important to note that it takes a year as its input parameter.
 * It is not just a date check; it is a foundation for handling calendars.
 * Basically, what it does is tell you whether the year has a 29 February.
 * In summary, this function returns true when the year is a leap year.
 */
function isLeapYear(year) {
  return (year % 4 === 0 && year % 100 !== 0) || year % 400 === 0;
}

module.exports = { isLeapYear };
